package si.goat.mobile.features.liveview.remotebrowser

import si.goat.mobile.designsystem.components.ownsKeyboard
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.FilterNone
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatConfirmDialog
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

internal const val REMOTE_BROWSER_DOCK_TAG = "remote-browser-dock"
internal const val REMOTE_BROWSER_CONTROLS_TAG = "remote-browser-controls"
internal const val REMOTE_BROWSER_STAGE_TAG = "remote-browser-stage"
private val MIN_PICTURE = 88.dp
private val SHORT_SCREEN = 620.dp
private val STOP_ROOM = 314.dp
/** Two lines of what went wrong with a step. */
private val STEP_ERROR = 44.dp

@Composable
fun RemoteBrowserScreen(
    viewModel: RemoteBrowserViewModel,
    onBack: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
    handoff: RemoteBrowserHandoff? = null,
    onStepDone: () -> Unit = {},
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors
    val focusManager = LocalFocusManager.current
    val lifecycleOwner = LocalLifecycleOwner.current
    val isDesktop = state.control.surface == RemoteBrowserSurface.DESKTOP
    var confirmingCloseTabId by remember { mutableStateOf<String?>(null) }
    var showsTabsSheet by remember { mutableStateOf(false) }

    DisposableEffect(lifecycleOwner, viewModel) {
        val observer = LifecycleEventObserver { _, event -> if (event == Lifecycle.Event.ON_STOP) viewModel.cancelAndReleaseControl() }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer); viewModel.cancelAndReleaseControl() }
    }
    BackHandler(enabled = onBack != null) { onBack?.invoke() }
    LaunchedEffect(state.leaveRequested) {
        if (state.leaveRequested) {
            viewModel.consumeLeave()
            onBack?.invoke()
        }
    }
    LaunchedEffect(state.canInteract) { if (!state.canInteract) focusManager.clearFocus() }
    LaunchedEffect(state.selectedTabId) { focusManager.clearFocus() }

    val baseTitle = stringResource(if (isDesktop) R.string.w11f_remote_desktop else R.string.w11f_remote_browser)
    val activeIdx = state.tabs.indexOfFirst { it.tabId == state.selectedTabId }
    val headerTitle = if (!isDesktop && activeIdx >= 0) remoteBrowserTabTitle(baseTitle, activeIdx) else baseTitle

    BoxWithConstraints(
        modifier = modifier.ownsKeyboard().fillMaxSize().background(colors.screen).windowInsetsPadding(WindowInsets.safeDrawing),
    ) {
        val isShort = maxHeight < SHORT_SCREEN
        // Stop stays above the scrolling controls while a whole row of them still fits under it.
        val pinsStop = isShort && maxHeight - (if (handoff?.error != null) STEP_ERROR else 0.dp) >= STOP_ROOM
        confirmingCloseTabId?.let { tabId ->
            GoatConfirmDialog(
                title = stringResource(R.string.hb_browser_close_tab_title),
                message = stringResource(R.string.hb_browser_close_tab_message),
                confirmLabel = stringResource(R.string.b21_a14_close_tab),
                dismissLabel = stringResource(R.string.action_cancel),
                onConfirm = {
                    confirmingCloseTabId = null
                    if (state.closabilityFor(tabId).isClosable) viewModel.closeTab(tabId)
                },
                onDismiss = { confirmingCloseTabId = null },
            )
        }

        if (showsTabsSheet) {
            RemoteBrowserTabsSheet(
                state = state,
                onSelectTab = viewModel::selectTab,
                onCloseTab = viewModel::closeTab,
                onCloseAllAgentTabs = viewModel::closeAllAgentTabs,
                onNewTab = if (state.canOpenPage && !state.showsOpenPageForm) viewModel::requestNewTab else null,
                onDismiss = { showsTabsSheet = false },
            )
        }

        if (state.askingForNewTab) RemoteBrowserNewTabDialog(state, viewModel)

        Column(Modifier.fillMaxSize()) {
            RemoteBrowserHeader(
                title = headerTitle,
                collapseLabel = stringResource(R.string.secondary_ux_collapse_view),
                state = state,
                onBack = onBack,
                onOpenTabsSheet = { showsTabsSheet = true },
                onNewTab = if (state.canOpenPage && !state.showsOpenPageForm) viewModel::requestNewTab else null,
            )
            RemoteBrowserBody(
                stage = {
                    // The tab that this picture was drawn for. Another one can be picked before the picture is reported.
                    val shownTabId = state.selectedTabId
                    val onPictureShown = remember(handoff, shownTabId) { { handoff?.shows(shownTabId) ?: Unit } }
                    CompositionLocalProvider(LocalPictureShown provides onPictureShown) {
                        RemoteBrowserStage(
                            state = state,
                            viewModel = viewModel,
                            onTap = viewModel::tap,
                            onScroll = viewModel::scroll,
                            modifier = Modifier.fillMaxSize().testTag(REMOTE_BROWSER_STAGE_TAG),
                        )
                    }
                },
                dock = {
                    Column {
                        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.border)
                        RemoteBrowserControlDock(
                            state = state,
                            viewModel = viewModel,
                            onOpenTabsSheet = { showsTabsSheet = true },
                            onRequestCloseTab = { confirmingCloseTabId = state.selectedTabId },
                            pinsStop = pinsStop,
                        )
                    }
                },
                footer = {
                    if (handoff != null) Column(Modifier.background(colors.card)) {
                        if (isShort) HorizontalDivider(Modifier.padding(bottom = 8.dp), thickness = GoatTokens.BorderWidth, color = colors.border)
                        RemoteBrowserHandoffBar(handoff, isShort, onDone = onStepDone, onLeave = { onBack?.invoke() })
                    }
                },
                modifier = Modifier.weight(1f),
            )
        }
    }
}

/** The picture gets what the controls leave, and never less than [MIN_PICTURE] while there is room. The [dock] scrolls then. */
@Composable
private fun RemoteBrowserBody(stage: @Composable () -> Unit, dock: @Composable () -> Unit, footer: @Composable () -> Unit, modifier: Modifier) {
    Layout(contents = listOf(stage, dock, footer), modifier = modifier) { (stages, docks, footers), constraints ->
        val loose = constraints.copy(minHeight = 0)
        val foot = footers.map { it.measure(loose) }
        val room = (constraints.maxHeight - foot.sumOf { it.height }).coerceAtLeast(0)
        val controls = docks.map { it.measure(loose.copy(maxHeight = room - minOf(MIN_PICTURE.roundToPx(), room / 2))) }
        val pictureHeight = (room - controls.sumOf { it.height }).coerceAtLeast(0)
        val picture = stages.map { it.measure(loose.copy(minHeight = pictureHeight, maxHeight = pictureHeight)) }
        layout(constraints.maxWidth, constraints.maxHeight) {
            var y = 0
            for (part in picture + controls + foot) {
                part.place(0, y)
                y += part.height
            }
        }
    }
}

internal fun remoteBrowserStopFillColor(isDark: Boolean): Color =
    if (isDark) Color(0xFFDC2626) else Color(0xFF9E1C22)

@Composable
private fun RemoteBrowserHeader(
    title: String,
    collapseLabel: String,
    state: RemoteBrowserUiState,
    onBack: (() -> Unit)?,
    onOpenTabsSheet: () -> Unit,
    onNewTab: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    Box(Modifier.fillMaxWidth().height(GoatTokens.HeaderRowHeight).padding(horizontal = 12.dp)) {
        if (onBack != null) {
            FloatingHeaderIconButton(
                icon = Icons.Rounded.KeyboardArrowDown,
                contentDescription = collapseLabel,
                onClick = onBack,
                modifier = Modifier.align(Alignment.CenterStart).testTag("remote-browser-collapse"),
            )
        }

        Row(
            modifier = Modifier
                .align(Alignment.Center)
                .padding(horizontal = 96.dp)
                .heightIn(min = GoatTokens.MinTouchTarget)
                .then(
                    if (state.showsTabsSheetTrigger) {
                        Modifier.clickable(role = Role.Button, onClick = onOpenTabsSheet)
                    } else {
                        Modifier
                    },
                ),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                text = title,
                fontSize = 15.sp,
                lineHeight = 20.sp,
                fontWeight = FontWeight.SemiBold,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.semantics { heading() },
            )
            if (state.showsTabsSheetTrigger) {
                Icon(
                    imageVector = Icons.Rounded.KeyboardArrowDown,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(16.dp),
                )
            }
        }

        Row(
            modifier = Modifier.align(Alignment.CenterEnd),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (state.showsTabsSheetTrigger) {
                TabsCountChipButton(
                    count = state.tabs.size,
                    contentDescription = stringResource(R.string.w11f_remote_tabs),
                    onClick = onOpenTabsSheet,
                    modifier = Modifier.testTag("remote-browser-header-tabs"),
                )
            } else if (onNewTab != null) {
                FloatingHeaderIconButton(
                    icon = Icons.Rounded.Add,
                    contentDescription = stringResource(R.string.b25_a4_new_tab),
                    onClick = onNewTab,
                )
            }
        }
    }
}

@Composable
private fun FloatingHeaderIconButton(
    icon: ImageVector,
    contentDescription: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    tint: Color = GoatTheme.colors.foreground,
) {
    val colors = GoatTheme.colors
    Surface(
        onClick = onClick,
        shape = CircleShape,
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        shadowElevation = 2.dp,
        modifier = modifier.size(GoatTokens.MinTouchTarget),
    ) {
        Box(contentAlignment = Alignment.Center) {
            Icon(icon, contentDescription, tint = tint, modifier = Modifier.size(20.dp))
        }
    }
}

@Composable
private fun TabsCountChipButton(
    count: Int,
    contentDescription: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Surface(
        onClick = onClick,
        shape = CircleShape,
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        shadowElevation = 2.dp,
        modifier = modifier
            .defaultMinSize(minWidth = GoatTokens.MinTouchTarget, minHeight = GoatTokens.MinTouchTarget)
            .semantics { this.contentDescription = contentDescription },
    ) {
        Row(
            modifier = Modifier.padding(horizontal = if (count > 0) 10.dp else 0.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp, Alignment.CenterHorizontally),
        ) {
            Icon(Icons.Rounded.FilterNone, contentDescription = null, tint = colors.foreground, modifier = Modifier.size(16.dp))
            if (count > 0) {
                Text(
                    text = count.toString(),
                    fontSize = 12.sp,
                    lineHeight = 16.sp,
                    fontWeight = FontWeight.SemiBold,
                    color = colors.foreground,
                )
            }
        }
    }
}
