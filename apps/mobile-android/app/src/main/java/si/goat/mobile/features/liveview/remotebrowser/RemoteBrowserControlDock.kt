package si.goat.mobile.features.liveview.remotebrowser

import android.content.ClipData
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.OpenInNew
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.ChevronLeft
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material.icons.rounded.DisabledByDefault
import androidx.compose.material.icons.rounded.Public
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Stop
import androidx.compose.material.icons.rounded.TouchApp
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.setClip
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.liveview.overlay.resolve

private val ControlCornerShape = RoundedCornerShape(10.dp)

@Composable
internal fun RemoteBrowserControlDock(
    state: RemoteBrowserUiState,
    viewModel: RemoteBrowserViewModel,
    onOpenTabsSheet: () -> Unit,
    onRequestCloseTab: () -> Unit,
    modifier: Modifier = Modifier,
    /** On a short screen the controls scroll, and Stop stays above them. */
    pinsStop: Boolean = false,
) {
    val colors = GoatTheme.colors
    val problem = state.errorMessage?.takeUnless { state.showsOpenPageForm || state.askingForNewTab }
    val notices = buildList {
        state.statusNotice?.let(::add)
        if (state.showStop) add(remoteBrowserStopDisclosure(state.remoteMachineName))
        if (state.browserStopped) add(REMOTE_BROWSER_STOPPED_STATUS)
    }
    val showsControls = !state.hasNothingToControl || state.hasControlLease
    if (!showsControls && !state.showsInteractiveAddressBar && problem == null && notices.isEmpty()) return

    Column(
        modifier = modifier
            .fillMaxWidth()
            .background(colors.card)
            .testTag(REMOTE_BROWSER_DOCK_TAG),
    ) {
        if (pinsStop && state.showStop) StopButton(state, viewModel::emergencyStop, Modifier.padding(start = 12.dp, top = 10.dp, end = 12.dp))
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .weight(1f, fill = false)
                .testTag(REMOTE_BROWSER_CONTROLS_TAG)
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 12.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            if (state.hasControlLease) {
                ActiveControlBar(
                    canRelease = state.canReleaseControl,
                    onRelease = viewModel::releaseControl,
                )
            }
            if (state.showsInteractiveAddressBar) AddressBar(state, viewModel)
            problem?.let { Text(it.resolve(), fontSize = 13.sp, lineHeight = 18.sp, color = colors.danger) }
            notices.forEach { Text(it.resolve(), fontSize = 13.sp, lineHeight = 18.sp, color = colors.foregroundMuted) }
            if (showsControls) {
                if (state.hasControlLease) {
                    DirectControlActionRow(state, viewModel, showsStop = state.showStop && !pinsStop)
                } else {
                    ViewModeActionDock(
                        state = state,
                        showsStop = state.showStop && !pinsStop,
                        onTakeControl = viewModel::takeControl,
                        onEmergencyStop = viewModel::emergencyStop,
                        onOpenTabsSheet = onOpenTabsSheet,
                        onRequestCloseTab = onRequestCloseTab,
                    )
                }
            }
            if (state.canInteract) {
                TextEntry(state, viewModel)
                RemoteBrowserKeyRow(onKey = viewModel::pressKey)
            }
        }
    }
}

@Composable
private fun ActiveControlBar(canRelease: Boolean, onRelease: () -> Unit) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Box(Modifier.size(7.dp).clip(CircleShape).background(colors.primary))
            Text(
                text = stringResource(R.string.secondary_ux_controlling_short),
                fontSize = 13.sp,
                lineHeight = 18.sp,
                fontWeight = FontWeight.SemiBold,
                color = colors.foreground,
            )
        }
        Spacer(Modifier.weight(1f))
        DockControlButton(
            label = stringResource(R.string.secondary_ux_release_short),
            enabled = canRelease,
            onClick = onRelease,
            accessibilityLabel = stringResource(R.string.w11f_remote_release_control),
            modifier = Modifier.testTag("remote-browser-release-control"),
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ViewModeActionDock(
    state: RemoteBrowserUiState,
    showsStop: Boolean,
    onTakeControl: () -> Unit,
    onEmergencyStop: () -> Unit,
    onOpenTabsSheet: () -> Unit,
    onRequestCloseTab: () -> Unit,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val uriHandler = LocalUriHandler.current
    var copied by remember { mutableStateOf(false) }
    var showsPcTabExplainer by remember { mutableStateOf(false) }

    LaunchedEffect(state.selectedTabId) {
        copied = false
        showsPcTabExplainer = false
    }

    val displayHost = state.activeTabDisplayHost
    val rawUrl = state.activeTabKnownUrl
    if (displayHost != null && rawUrl != null) {
        val copyLabel = stringResource(R.string.secondary_ux_copy_page_url, displayHost)
        val openExtLabel = stringResource(R.string.secondary_ux_open_in_browser)
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Row(
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .clip(ControlCornerShape)
                    .background(colors.groupedCard)
                    .clickable(role = Role.Button) {
                        if (context.setClip(ClipData.newPlainText(copyLabel, rawUrl))) copied = true
                    }
                    .padding(horizontal = 12.dp)
                    .semantics(mergeDescendants = true) { contentDescription = copyLabel }
                    .testTag("remote-browser-view-url-pill"),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = if (copied) Icons.Rounded.Check else Icons.Rounded.Public,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(15.dp),
                )
                Text(
                    text = if (copied) stringResource(R.string.secondary_ux_copied_url) else displayHost,
                    fontSize = 13.sp,
                    lineHeight = 18.sp,
                    fontWeight = FontWeight.Medium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Icon(
                    imageVector = Icons.Rounded.ContentCopy,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(14.dp),
                )
            }
            RemoteBrowserHostUrl.safeExternalUrl(rawUrl)?.let { safeUrl ->
                Surface(
                    onClick = { runCatching { uriHandler.openUri(safeUrl) } },
                    shape = ControlCornerShape,
                    color = colors.groupedCard,
                    modifier = Modifier
                        .size(GoatTokens.MinTouchTarget)
                        .testTag("remote-browser-view-open-external"),
                ) {
                    Box(contentAlignment = Alignment.Center) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Rounded.OpenInNew,
                            contentDescription = openExtLabel,
                            tint = colors.foreground,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                }
            }
        }
    }

    val closability = state.activeTabClosability
    if (showsPcTabExplainer && closability.isBlockedPersonalPcTab) {
        Text(
            text = stringResource(R.string.secondary_ux_pc_tab_explainer),
            fontSize = 12.sp,
            lineHeight = 16.sp,
            color = colors.foregroundMuted,
            modifier = Modifier.testTag("remote-browser-pc-tab-notice"),
        )
    }

    val showsTakeControl = state.liveAccess != RemoteBrowserLiveAccess.VIEW
    FlowRow(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (showsStop) StopButton(state, onEmergencyStop)
        if (showsTakeControl) {
            DockControlButton(
                label = stringResource(R.string.secondary_ux_take_control),
                icon = Icons.Rounded.TouchApp,
                isPrimary = true,
                enabled = state.canTakeControl,
                onClick = onTakeControl,
                modifier = Modifier.testTag("remote-browser-take-control"),
            )
        }
        if (closability.isClosable || closability.isBlockedPersonalPcTab) {
            val isPersonal = closability.isBlockedPersonalPcTab
            DockControlButton(
                label = stringResource(R.string.b21_a14_close_tab),
                icon = Icons.Rounded.DisabledByDefault,
                isDangerText = !isPersonal,
                isMuted = isPersonal,
                enabled = state.closingTabId == null,
                accessibilityLabel = if (isPersonal) {
                    stringResource(R.string.secondary_ux_pc_tab_explainer)
                } else {
                    stringResource(R.string.b21_a14_close_tab)
                },
                onClick = { if (isPersonal) showsPcTabExplainer = true else onRequestCloseTab() },
                modifier = Modifier.testTag("remote-browser-dock-close-tab"),
            )
        }
    }
}

@Composable
private fun StopButton(state: RemoteBrowserUiState, onStop: () -> Unit, modifier: Modifier = Modifier) {
    val label = when {
        state.stopInFlight -> R.string.w11f_remote_stopping
        state.control.surface == RemoteBrowserSurface.DESKTOP -> R.string.w11f_remote_stop_screen_control
        else -> R.string.w11f_remote_stop_browser_control
    }
    DockControlButton(stringResource(label), enabled = !state.stopInFlight, onClick = onStop, modifier = modifier, icon = Icons.Rounded.Stop, isDestructive = true)
}

@Composable
private fun DirectControlActionRow(state: RemoteBrowserUiState, viewModel: RemoteBrowserViewModel, showsStop: Boolean) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        if (state.control.surface == RemoteBrowserSurface.BROWSER) {
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                HistoryButton(Icons.Rounded.ChevronLeft, stringResource(R.string.w11f_remote_back), viewModel::goBack)
                HistoryButton(Icons.Rounded.ChevronRight, stringResource(R.string.w11f_remote_forward), viewModel::goForward)
                HistoryButton(Icons.Rounded.Refresh, stringResource(R.string.w11f_remote_reload_page), viewModel::reload)
            }
        } else {
            Spacer(Modifier.size(1.dp))
        }
        if (showsStop) StopButton(state, viewModel::emergencyStop)
    }
}

@Composable
private fun HistoryButton(icon: ImageVector, description: String, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    Surface(
        onClick = onClick,
        shape = ControlCornerShape,
        color = colors.groupedCard,
        modifier = Modifier.size(GoatTokens.MinTouchTarget),
    ) {
        Box(contentAlignment = Alignment.Center) {
            Icon(icon, contentDescription = description, tint = colors.foreground, modifier = Modifier.size(20.dp))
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
                value = state.addressText,
                onValueChange = viewModel::updateAddress,
                placeholder = stringResource(R.string.w11f_remote_enter_url),
                accessibilityLabel = stringResource(R.string.w11f_remote_address),
                enabled = canEdit,
                isError = state.addressError != null,
                keyboardOptions = KeyboardOptions(
                    capitalization = KeyboardCapitalization.None,
                    autoCorrectEnabled = false,
                    keyboardType = KeyboardType.Uri,
                    imeAction = ImeAction.Go,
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
                DockControlButton(goLabel, isPrimary = canGo, enabled = canGo, onClick = viewModel::submitAddress)
            }
        }
        state.addressError?.let { error ->
            Text(error.resolve(), fontSize = 13.sp, lineHeight = 18.sp, color = colors.danger, modifier = Modifier.padding(horizontal = 12.dp))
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
            value = state.textDraft,
            onValueChange = viewModel::updateTextDraft,
            placeholder = placeholder,
            accessibilityLabel = placeholder,
            enabled = true,
            isError = false,
            keyboardOptions = KeyboardOptions(
                capitalization = KeyboardCapitalization.None,
                autoCorrectEnabled = false,
                imeAction = ImeAction.Send,
            ),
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
        DockControlButton(
            label = stringResource(R.string.w11f_remote_send),
            isPrimary = state.textDraft.isNotEmpty(),
            enabled = state.textDraft.isNotEmpty(),
            onClick = viewModel::sendTextDraft,
        )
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
            .clip(ControlCornerShape)
            .background(container)
            .border(GoatTokens.BorderWidth, borderColor, ControlCornerShape)
            .padding(horizontal = 12.dp),
        contentAlignment = Alignment.CenterStart,
    ) {
        BasicTextField(
            value = value,
            onValueChange = onValueChange,
            enabled = enabled,
            singleLine = true,
            textStyle = TextStyle(fontSize = 16.sp, lineHeight = 20.sp, color = textColor),
            cursorBrush = SolidColor(colors.foreground),
            keyboardOptions = keyboardOptions,
            keyboardActions = keyboardActions,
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

@Composable
internal fun DockControlButton(
    label: String,
    enabled: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    icon: ImageVector? = null,
    isPrimary: Boolean = false,
    isDestructive: Boolean = false,
    isDangerText: Boolean = false,
    isMuted: Boolean = false,
    accessibilityLabel: String? = null,
) {
    val colors = GoatTheme.colors
    val stopFill = remoteBrowserStopFillColor(colors.isDark)
    val container = when {
        isDestructive -> if (enabled) stopFill else stopFill.copy(alpha = 0.65f)
        isPrimary && enabled -> colors.primary
        else -> colors.groupedCard
    }
    val contentColor = when {
        isDestructive -> Color.White
        isPrimary && enabled -> colors.onPrimary
        isDangerText -> colors.danger
        isMuted || !enabled -> colors.foregroundMuted
        else -> colors.foreground
    }
    Surface(
        onClick = onClick,
        enabled = enabled,
        shape = ControlCornerShape,
        color = container,
        modifier = modifier
            .defaultMinSize(minWidth = GoatTokens.MinTouchTarget, minHeight = GoatTokens.MinTouchTarget)
            .then(
                if (accessibilityLabel != null) Modifier.semantics { contentDescription = accessibilityLabel } else Modifier,
            ),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
            horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.CenterHorizontally),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (icon != null) Icon(icon, null, tint = contentColor, modifier = Modifier.size(15.dp))
            Text(
                text = label,
                fontSize = 13.sp,
                lineHeight = 18.sp,
                fontWeight = FontWeight.SemiBold,
                color = contentColor,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}
