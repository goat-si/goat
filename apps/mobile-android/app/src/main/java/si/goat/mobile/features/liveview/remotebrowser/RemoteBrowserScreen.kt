package si.goat.mobile.features.liveview.remotebrowser

import android.graphics.BitmapFactory
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.gestures.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.*
import androidx.compose.foundation.text.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.*
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.*
import androidx.compose.ui.text.style.*
import androidx.compose.ui.unit.*
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlin.math.max
import kotlin.math.roundToInt
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatConfirmDialog
import si.goat.mobile.features.liveview.overlay.Wave11FText
import si.goat.mobile.features.liveview.overlay.resolve
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

internal const val REMOTE_BROWSER_DOCK_TAG = "remote-browser-dock"

@Composable
fun RemoteBrowserScreen(
    viewModel: RemoteBrowserViewModel,
    onBack: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors
    val focusManager = LocalFocusManager.current
    val lifecycleOwner = LocalLifecycleOwner.current
    val isDesktop = state.control.surface == RemoteBrowserSurface.DESKTOP
    var confirmingCloseTabId by remember { mutableStateOf<String?>(null) }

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

    Column(
        modifier = modifier.fillMaxSize().background(colors.screen).windowInsetsPadding(WindowInsets.safeDrawing),
    ) {
        RemoteBrowserHeader(
            title = stringResource(if (isDesktop) R.string.w11f_remote_desktop else R.string.w11f_remote_browser),
            closeLabel = stringResource(R.string.w11f_remote_close_browser),
            tabs = state.tabs,
            selectedTabId = state.selectedTabId,
            onBack = onBack,
            onSelectTab = viewModel::selectTab,
            canCloseTab = state.canCloseTab,
            onCloseTab = { confirmingCloseTabId = state.selectedTabId },
            onNewTab = if (state.canOpenPage && !state.showsOpenPageForm) viewModel::requestNewTab else null,
        )
        // Closing ends the page on its computer, where an agent may still be using it, so the phone asks first. The host
        // only closes for live control access (canCloseTab), and the check runs again when the person confirms.
        confirmingCloseTabId?.let { tabId ->
            GoatConfirmDialog(
                title = stringResource(R.string.hb_browser_close_tab_title),
                message = stringResource(R.string.hb_browser_close_tab_message),
                confirmLabel = stringResource(R.string.b21_a14_close_tab),
                dismissLabel = stringResource(R.string.action_cancel),
                onConfirm = {
                    confirmingCloseTabId = null
                    if (state.canCloseTab && state.selectedTabId == tabId) viewModel.closeTab(tabId)
                },
                onDismiss = { confirmingCloseTabId = null },
            )
        }
        if (state.askingForNewTab) RemoteBrowserNewTabDialog(state, viewModel)
        if (state.canInteract) ControllingStrip()
        RemoteBrowserStage(
            state = state,
            viewModel = viewModel,
            onTap = viewModel::tap,
            onScroll = viewModel::scroll,
            modifier = Modifier.weight(1f).fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp),
        )
        RemoteBrowserControlDock(
            state = state,
            viewModel = viewModel,
        )
    }
}

@Composable
private fun RemoteBrowserHeader(
    title: String,
    closeLabel: String,
    tabs: List<RemoteBrowserTab>,
    selectedTabId: String?,
    onBack: (() -> Unit)?,
    onSelectTab: (String) -> Unit,
    canCloseTab: Boolean,
    onCloseTab: () -> Unit,
    onNewTab: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    Box(Modifier.fillMaxWidth().height(GoatTokens.HeaderRowHeight).padding(horizontal = 12.dp)) {
        Text(
            text = title, fontSize = 17.sp, lineHeight = 22.sp, fontWeight = FontWeight.SemiBold,
            color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis,
            modifier = Modifier.align(Alignment.Center).padding(horizontal = 56.dp).semantics { heading() },
        )
        if (onBack != null) FloatingHeaderIconButton(Icons.Rounded.Close, closeLabel, onBack, Modifier.align(Alignment.CenterStart))
        if (tabs.size > 1 || canCloseTab || onNewTab != null) {
            TabsMenuButton(tabs, selectedTabId, onSelectTab, canCloseTab, onCloseTab, onNewTab, Modifier.align(Alignment.CenterEnd))
        }
    }
}

@Composable
private fun FloatingHeaderIconButton(
    icon: ImageVector,
    contentDescription: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Surface(
        onClick = onClick, shape = CircleShape, color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border), shadowElevation = 2.dp,
        modifier = modifier.size(GoatTokens.MinTouchTarget),
    ) {
        Box(contentAlignment = Alignment.Center) {
            Icon(icon, contentDescription, tint = colors.foreground, modifier = Modifier.size(20.dp))
        }
    }
}

@Composable
private fun TabsMenuButton(
    tabs: List<RemoteBrowserTab>,
    selectedTabId: String?,
    onSelectTab: (String) -> Unit,
    canCloseTab: Boolean,
    onCloseTab: () -> Unit,
    onNewTab: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    var expanded by remember { mutableStateOf(false) }
    Box(modifier = modifier) {
        FloatingHeaderIconButton(Icons.Rounded.FilterNone, stringResource(R.string.w11f_remote_tabs), { expanded = true })
        DropdownMenu(
            expanded = expanded, onDismissRequest = { expanded = false },
            shape = RoundedCornerShape(GoatTokens.CardRadius), containerColor = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        ) {
            val browserLabel = stringResource(R.string.w11f_remote_browser)
            val selectedLabel = stringResource(R.string.w11f_remote_selected)
            tabs.forEachIndexed { index, tab ->
                val isSelected = tab.tabId == selectedTabId
                DropdownMenuItem(
                    text = {
                        Text(
                            text = remoteBrowserTabTitle(browserLabel, index),
                            fontSize = 15.sp, lineHeight = 20.sp,
                            fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Normal,
                            color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis,
                        )
                    },
                    trailingIcon = if (isSelected) {
                        { Icon(Icons.Rounded.Check, selectedLabel, tint = colors.foreground, modifier = Modifier.size(18.dp)) }
                    } else null,
                    onClick = { expanded = false; onSelectTab(tab.tabId) },
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                )
            }
            if (tabs.isNotEmpty()) HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.border)
            onNewTab?.let { openNewTab ->
                DropdownMenuItem(
                    text = { Text(stringResource(R.string.b25_a4_new_tab), fontSize = 15.sp, lineHeight = 20.sp, color = colors.foreground) },
                    leadingIcon = { Icon(Icons.Rounded.Add, null, tint = colors.foreground, modifier = Modifier.size(18.dp)) },
                    onClick = { expanded = false; openNewTab() },
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                )
            }
            // RN BrowserTabMenu.tsx:81-86: "Close tab" is the menu's destructive action.
            val closeColor = if (canCloseTab) colors.danger else colors.foregroundMuted
            DropdownMenuItem(
                text = { Text(stringResource(R.string.b21_a14_close_tab), fontSize = 15.sp, lineHeight = 20.sp, color = closeColor) },
                leadingIcon = { Icon(Icons.Rounded.Close, null, tint = closeColor, modifier = Modifier.size(18.dp)) },
                enabled = canCloseTab,
                onClick = { expanded = false; onCloseTab() },
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ControllingStrip() {
    val colors = GoatTheme.colors
    FlowRow(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.groupedCard)
            .padding(horizontal = GoatTokens.HeaderEdgePadding, vertical = 8.dp)
            .semantics(mergeDescendants = true) {},
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        Row(
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier.padding(end = 8.dp),
        ) {
            Icon(Icons.Rounded.NearMe, null, tint = colors.foreground, modifier = Modifier.size(14.dp))
            Text(
                text = stringResource(R.string.w11f_remote_you_are_controlling),
                fontSize = 13.sp, lineHeight = 18.sp, fontWeight = FontWeight.SemiBold,
                color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis,
            )
        }
        Text(
            text = stringResource(R.string.w11f_remote_tap_release_when_done),
            fontSize = 13.sp, lineHeight = 18.sp, color = colors.foregroundMuted,
            maxLines = 1, overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
private fun RemoteBrowserStage(
    state: RemoteBrowserUiState,
    viewModel: RemoteBrowserViewModel,
    onTap: (Double, Double, Double, Double) -> Unit,
    onScroll: (Double, Double, Double, Double, Double, Double, Double, Double) -> Unit,
    modifier: Modifier = Modifier,
) {
    val frame = state.frame
    Box(modifier = modifier, contentAlignment = Alignment.Center) {
        if (frame != null && state.unavailableReason == null) {
            RemoteBrowserPictureCard(
                frame = frame, surface = state.control.surface, showsCursor = state.showsCursor,
                interactionKey = state.selectedTabId to state.canInteract, onTap = onTap, onScroll = onScroll,
            )
        } else if (state.showsOpenPageForm) {
            RemoteBrowserOpenPageForm(state, viewModel)
        } else {
            RemoteBrowserCurtain(state)
        }
    }
}

@Composable
private fun RemoteBrowserPictureCard(
    frame: RemoteBrowserFrame.Image,
    surface: RemoteBrowserSurface,
    showsCursor: Boolean,
    interactionKey: Pair<String?, Boolean>,
    onTap: (Double, Double, Double, Double) -> Unit,
    onScroll: (Double, Double, Double, Double, Double, Double, Double, Double) -> Unit,
) {
    val colors = GoatTheme.colors
    var bitmap by remember { mutableStateOf<ImageBitmap?>(null) }
    LaunchedEffect(frame) {
        val decoded = withContext(Dispatchers.Default) {
            runCatching { BitmapFactory.decodeByteArray(frame.bytes, 0, frame.bytes.size)?.asImageBitmap() }.getOrNull()
        }
        if (decoded != null) bitmap = decoded
    }
    val aspect = if (frame.width > 0 && frame.height > 0) frame.width.toFloat() / frame.height.toFloat() else 16f / 10f
    var layout by remember { mutableStateOf(IntSize.Zero) }
    var dragStart by remember { mutableStateOf(Offset.Zero) }
    var dragPrevious by remember { mutableStateOf(Offset.Zero) }

    Surface(
        shape = RoundedCornerShape(12.dp),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.aspectRatio(aspect),
    ) {
        Box(
            modifier = Modifier
                .fillMaxSize()
                .onSizeChanged { layout = it }
                .pointerInput(layout, interactionKey) {
                    detectTapGestures { offset ->
                        onTap(layout.width.toDouble(), layout.height.toDouble(), offset.x.toDouble(), offset.y.toDouble())
                    }
                }
                .then(
                    if (surface == RemoteBrowserSurface.BROWSER) {
                        Modifier.pointerInput(layout, interactionKey) {
                            detectDragGestures(
                                onDragStart = { offset -> dragStart = offset; dragPrevious = offset },
                                onDrag = { change, _ ->
                                    val current = change.position
                                    onScroll(
                                        layout.width.toDouble(), layout.height.toDouble(),
                                        dragStart.x.toDouble(), dragStart.y.toDouble(),
                                        dragPrevious.x.toDouble(), dragPrevious.y.toDouble(),
                                        current.x.toDouble(), current.y.toDouble(),
                                    )
                                    dragPrevious = current
                                },
                            )
                        }
                    } else Modifier,
                ),
        ) {
            val currentBitmap = bitmap
            if (currentBitmap != null) {
                Image(currentBitmap, null, contentScale = ContentScale.Fit, modifier = Modifier.fillMaxSize())
            }
            val cursor = frame.cursor
            if (showsCursor && cursor != null && layout.width > 0 && layout.height > 0) {
                val fitted = containFit(
                    layout.width.toDouble(), layout.height.toDouble(),
                    frame.width.toDouble().takeIf { frame.width > 0 },
                    frame.height.toDouble().takeIf { frame.height > 0 },
                )
                if (fitted != null) {
                    val x = fitted.left + cursor.fx.coerceIn(0.0, 1.0) * fitted.width
                    val y = fitted.top + cursor.fy.coerceIn(0.0, 1.0) * fitted.height
                    val agentCursorLabel = stringResource(R.string.w11f_remote_agent_cursor)
                    Box(
                        modifier = Modifier
                            .offset { IntOffset(x.roundToInt(), y.roundToInt()) }
                            .size(12.dp)
                            .clip(CircleShape)
                            .background(colors.primary)
                            .border(1.5.dp, colors.onPrimary, CircleShape)
                            .semantics { contentDescription = agentCursorLabel },
                    )
                }
            }
        }
    }
}

@Composable
private fun RemoteBrowserCurtain(state: RemoteBrowserUiState) {
    val colors = GoatTheme.colors
    val isDesktop = state.control.surface == RemoteBrowserSurface.DESKTOP
    val message = when (state.unavailableReason) {
        "windowGone" -> Wave11FText.Res(if (isDesktop) R.string.b26_live_no_window else R.string.b26_live_no_tabs)
        else -> state.unavailableMessage
    }
    if (message == null) {
        val loadingLabel = stringResource(R.string.w11f_remote_loading)
        CircularProgressIndicator(
            color = colors.foregroundMuted, strokeWidth = 2.dp,
            modifier = Modifier.size(24.dp).semantics { contentDescription = loadingLabel },
        )
        return
    }
    Column(
        modifier = Modifier.padding(horizontal = 24.dp).widthIn(max = 320.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Icon(
            imageVector = unavailableIcon(state.unavailableReason),
            contentDescription = null,
            tint = colors.foregroundMuted,
            modifier = Modifier.size(26.dp),
        )
        Text(message.resolve(), fontSize = 15.sp, lineHeight = 20.sp, color = colors.foregroundMuted, textAlign = TextAlign.Center)
        if (isDesktop && state.unavailableReason == "windowGone") {
            Text(
                text = stringResource(R.string.b26_live_no_window_detail),
                fontSize = 13.sp, lineHeight = 18.sp, color = colors.foregroundMuted, textAlign = TextAlign.Center,
            )
        }
        if (isDesktop && state.unavailableReason == "stopped") {
            Text(
                text = REMOTE_BROWSER_RESUME_ON_DESKTOP.resolve(),
                fontSize = 13.sp, lineHeight = 18.sp, color = colors.foregroundMuted, textAlign = TextAlign.Center,
            )
        }
    }
}

private fun unavailableIcon(reason: String?): ImageVector = when (reason) {
    REMOTE_BROWSER_PRIVACY_REASON,
    "screenRecordingNotGranted", "appNotApproved", "permission_denied", "not_authorized",
    "live_access_off", "live_access_view_only", "live_access_revoked",
    -> Icons.Rounded.Lock
    "paused", "person_in_control" -> Icons.Rounded.AccountCircle
    "stopped", "host_unsupported", "unsupported", "remote_unsupported" -> Icons.Rounded.Block
    REMOTE_BROWSER_FINISHED_REASON -> Icons.Rounded.Check
    "windowGone", "windowUnknown" -> Icons.Rounded.Language
    "disconnected" -> Icons.Rounded.WifiOff
    else -> Icons.Rounded.WarningAmber
}

@Composable
private fun RemoteBrowserControlDock(
    state: RemoteBrowserUiState,
    viewModel: RemoteBrowserViewModel,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val problem = state.errorMessage?.takeUnless { state.showsOpenPageForm || state.askingForNewTab }
    val notices = buildList {
        state.statusNotice?.let(::add)
        if (state.showStop) add(remoteBrowserStopDisclosure(state.remoteMachineName))
        if (state.browserStopped) add(REMOTE_BROWSER_STOPPED_STATUS)
    }
    // Without a page or window nothing here could act on one. A lease the phone still holds can always be given back.
    val showsControls = !state.hasNothingToControl || state.hasControlLease
    if (!showsControls && !state.showsAddressBar && problem == null && notices.isEmpty()) return
    Column(
        modifier = modifier
            .fillMaxWidth()
            .background(colors.card)
            .testTag(REMOTE_BROWSER_DOCK_TAG),
    ) {
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.border)
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 12.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            if (state.showsAddressBar) AddressBar(state, viewModel)
            problem?.let { Text(it.resolve(), fontSize = 13.sp, lineHeight = 18.sp, color = colors.danger) }
            notices.forEach { Text(it.resolve(), fontSize = 13.sp, lineHeight = 18.sp, color = colors.foregroundMuted) }
            if (showsControls) ControlRow(state, viewModel)
            if (state.canInteract) {
                TextEntry(state, viewModel)
                RemoteBrowserKeyRow(onKey = viewModel::pressKey)
            }
        }
    }
}

@Composable
private fun AddressBar(state: RemoteBrowserUiState, viewModel: RemoteBrowserViewModel) {
    val colors = GoatTheme.colors
    val canEdit = state.canInteract && !state.addressOpening
    val canGo = canEdit && state.addressText.trim().isNotEmpty()
    val goLabel = stringResource(R.string.w11f_remote_go)
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            RecessedCapsuleField(
                value = state.addressText, onValueChange = viewModel::updateAddress,
                placeholder = stringResource(R.string.w11f_remote_enter_url), accessibilityLabel = stringResource(R.string.w11f_remote_address),
                enabled = canEdit, isError = state.addressError != null,
                keyboardOptions = KeyboardOptions(
                    capitalization = KeyboardCapitalization.None, autoCorrectEnabled = false,
                    keyboardType = KeyboardType.Uri, imeAction = ImeAction.Go,
                ),
                keyboardActions = KeyboardActions(onGo = { if (canGo) viewModel.submitAddress() }),
                modifier = Modifier.weight(1f),
            )
            if (state.addressOpening) {
                Box(
                    modifier = Modifier
                        .defaultMinSize(minWidth = 56.dp, minHeight = GoatTokens.MinTouchTarget)
                        .semantics { contentDescription = goLabel },
                    contentAlignment = Alignment.Center,
                ) {
                    CircularProgressIndicator(color = colors.foregroundMuted, strokeWidth = 2.dp, modifier = Modifier.size(20.dp))
                }
            } else {
                DockSecondaryCapsuleButton(goLabel, enabled = canGo, onClick = viewModel::submitAddress)
            }
        }
        state.addressError?.let { error ->
            Text(error.resolve(), fontSize = 13.sp, lineHeight = 18.sp, color = colors.danger, modifier = Modifier.padding(horizontal = 16.dp))
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ControlRow(state: RemoteBrowserUiState, viewModel: RemoteBrowserViewModel) {
    val isBrowser = state.control.surface == RemoteBrowserSurface.BROWSER
    val showsLeaseButton = state.hasControlLease || state.liveAccess != RemoteBrowserLiveAccess.VIEW
    val hasControls = state.showStop || showsLeaseButton
    if (!isBrowser && !hasControls) return

    val controlsContent: @Composable () -> Unit = {
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            if (state.showStop) {
                val labelRes = when {
                    state.stopInFlight -> R.string.w11f_remote_stopping
                    state.control.surface == RemoteBrowserSurface.DESKTOP -> R.string.w11f_remote_stop_screen_control
                    else -> R.string.w11f_remote_stop_browser_control
                }
                DockSecondaryCapsuleButton(
                    label = stringResource(labelRes), icon = Icons.Rounded.Stop, isDestructive = true,
                    enabled = !state.stopInFlight, onClick = viewModel::emergencyStop,
                )
            }
            if (showsLeaseButton) {
                val leased = state.hasControlLease
                DockSecondaryCapsuleButton(
                    label = stringResource(if (leased) R.string.w11f_remote_release_control else R.string.w11f_remote_take_control),
                    enabled = if (leased) state.canReleaseControl else state.canTakeControl,
                    onClick = { if (leased) viewModel.releaseControl() else viewModel.takeControl() },
                )
            }
        }
    }

    when {
        !isBrowser -> Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) { controlsContent() }
        !hasControls -> HistoryButtons(state.canInteract, viewModel)
        else -> AdaptiveControlRow({ HistoryButtons(state.canInteract, viewModel) }, controlsContent)
    }
}

@Composable
private fun AdaptiveControlRow(leading: @Composable () -> Unit, trailing: @Composable () -> Unit) {
    Layout(modifier = Modifier.fillMaxWidth(), content = { leading(); trailing() }) { measurables, constraints ->
        val gapPx = 12.dp.roundToPx()
        val rowGapPx = 6.dp.roundToPx()
        val loose = constraints.copy(minWidth = 0, minHeight = 0)
        val first = measurables[0].measure(loose)
        val second = measurables[1].measure(loose)
        val maxWidth = constraints.maxWidth
        if (first.width + gapPx + second.width <= maxWidth) {
            val height = max(first.height, second.height)
            layout(maxWidth, height) {
                first.placeRelative(0, (height - first.height) / 2)
                second.placeRelative(maxWidth - second.width, (height - second.height) / 2)
            }
        } else {
            val height = first.height + rowGapPx + second.height
            layout(maxWidth, height) {
                first.placeRelative(0, 0)
                second.placeRelative((maxWidth - second.width).coerceAtLeast(0), first.height + rowGapPx)
            }
        }
    }
}

@Composable
private fun HistoryButtons(enabled: Boolean, viewModel: RemoteBrowserViewModel) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        HistoryButton(Icons.Rounded.ChevronLeft, stringResource(R.string.w11f_remote_back), enabled, viewModel::goBack)
        HistoryButton(Icons.Rounded.ChevronRight, stringResource(R.string.w11f_remote_forward), enabled, viewModel::goForward)
        HistoryButton(Icons.Rounded.Refresh, stringResource(R.string.w11f_remote_reload_page), enabled, viewModel::reload)
    }
}

@Composable
private fun HistoryButton(icon: ImageVector, description: String, enabled: Boolean, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    Surface(
        onClick = onClick,
        enabled = enabled,
        shape = CircleShape,
        color = if (enabled) colors.groupedCard else colors.screen,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.size(GoatTokens.MinTouchTarget),
    ) {
        Box(contentAlignment = Alignment.Center) {
            Icon(
                imageVector = icon,
                contentDescription = description,
                tint = if (enabled) colors.foreground else colors.foregroundMuted.copy(alpha = 0.55f),
                modifier = Modifier.size(20.dp),
            )
        }
    }
}

@Composable
private fun TextEntry(state: RemoteBrowserUiState, viewModel: RemoteBrowserViewModel) {
    val placeholder = stringResource(
        if (state.control.surface == RemoteBrowserSurface.BROWSER) R.string.w11f_remote_type_into_browser else R.string.w11f_remote_type_text,
    )
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
        RecessedCapsuleField(
            value = state.textDraft, onValueChange = viewModel::updateTextDraft,
            placeholder = placeholder, accessibilityLabel = placeholder,
            enabled = true, isError = false,
            keyboardOptions = KeyboardOptions(
                capitalization = KeyboardCapitalization.None, autoCorrectEnabled = false, imeAction = ImeAction.Send,
            ),
            // With nothing typed, Send, Backspace and the arrow keys belong to the page.
            keyboardActions = KeyboardActions(
                onSend = { if (state.textDraft.isNotEmpty()) viewModel.sendTextDraft() else viewModel.pressKey(RemoteBrowserKey.ENTER) },
            ),
            modifier = Modifier.weight(1f).onPreviewKeyEvent { event ->
                val key = RemoteBrowserKey.fromAndroid(event.nativeKeyEvent.keyCode)
                    ?.takeIf { state.textDraft.isEmpty() || it == RemoteBrowserKey.TAB || it == RemoteBrowserKey.ESCAPE }
                if (key != null && event.type == KeyEventType.KeyDown) viewModel.pressKey(key)
                key != null
            },
        )
        DockSecondaryCapsuleButton(stringResource(R.string.w11f_remote_send), enabled = state.textDraft.isNotEmpty(), onClick = viewModel::sendTextDraft)
    }
}

@Composable
internal fun RecessedCapsuleField(
    value: String,
    onValueChange: (String) -> Unit,
    placeholder: String,
    accessibilityLabel: String,
    enabled: Boolean,
    isError: Boolean,
    keyboardOptions: KeyboardOptions,
    keyboardActions: KeyboardActions,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val container = if (enabled) colors.groupedCard else colors.screen
    val textColor = if (enabled) colors.foreground else colors.foregroundMuted
    val placeholderColor = if (enabled) colors.foregroundMuted else colors.foregroundTertiary
    val borderColor = if (isError) colors.danger else colors.border
    Box(
        modifier = modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clip(CircleShape)
            .background(container)
            .border(GoatTokens.BorderWidth, borderColor, CircleShape)
            .padding(horizontal = 16.dp),
        contentAlignment = Alignment.CenterStart,
    ) {
        BasicTextField(
            value = value, onValueChange = onValueChange, enabled = enabled, singleLine = true,
            textStyle = TextStyle(fontSize = 16.sp, lineHeight = 20.sp, color = textColor),
            cursorBrush = SolidColor(colors.foreground),
            keyboardOptions = keyboardOptions, keyboardActions = keyboardActions,
            modifier = Modifier.fillMaxWidth().semantics { contentDescription = accessibilityLabel },
            decorationBox = { innerTextField ->
                if (value.isEmpty()) {
                    Text(placeholder, fontSize = 16.sp, lineHeight = 20.sp, color = placeholderColor, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                innerTextField()
            },
        )
    }
}

internal fun remoteBrowserStopFillColor(isDark: Boolean): androidx.compose.ui.graphics.Color =
    if (isDark) androidx.compose.ui.graphics.Color(0xFFDC2626) else androidx.compose.ui.graphics.Color(0xFF9E1C22)

@Composable
internal fun DockSecondaryCapsuleButton(
    label: String,
    enabled: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    icon: ImageVector? = null,
    isDestructive: Boolean = false,
) {
    val colors = GoatTheme.colors
    val stopFill = remoteBrowserStopFillColor(colors.isDark)
    val container = when {
        isDestructive -> if (enabled) stopFill else stopFill.copy(alpha = 0.65f)
        enabled -> colors.groupedCard
        else -> colors.screen
    }
    val contentColor = when {
        isDestructive -> androidx.compose.ui.graphics.Color.White
        !enabled -> colors.foregroundMuted
        else -> colors.foreground
    }
    Surface(
        onClick = onClick,
        enabled = enabled,
        shape = CircleShape,
        color = container,
        border = if (isDestructive) null else BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.defaultMinSize(minWidth = GoatTokens.MinTouchTarget, minHeight = GoatTokens.MinTouchTarget),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 16.dp, vertical = 10.dp),
            horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.CenterHorizontally),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (icon != null) Icon(icon, null, tint = contentColor, modifier = Modifier.size(14.dp))
            Text(
                text = label,
                fontSize = 13.sp,
                lineHeight = 18.sp,
                fontWeight = if (isDestructive) FontWeight.SemiBold else FontWeight.Medium,
                color = contentColor,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}
