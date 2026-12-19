package si.goat.mobile.features.devicepreview

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.FilterNone
import androidx.compose.material.icons.rounded.Home
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.PowerSettingsNew
import androidx.compose.material.icons.rounded.RotateRight
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.R
import si.goat.mobile.features.wave11f.resolve
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

private val FloatingBarInset: Dp = 4.dp
private val FloatingBarEdgePadding: Dp = 12.dp
private val FloatingBarElevation: Dp = 8.dp
private val BarIconSize: Dp = 18.dp
private val BannerCornerRadius: Dp = 10.dp
private const val ControlsScrimAlpha: Float = 0.30f

@Composable
fun DevicePreviewScreen(
    viewModel: DevicePreviewViewModel,
    onClose: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
    onRetryLoad: () -> Unit = {},
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val lifecycleOwner = LocalLifecycleOwner.current
    val colors = GoatTheme.colors

    DisposableEffect(lifecycleOwner, viewModel) {
        val observer = LifecycleEventObserver { _, event ->
            when (event) {
                Lifecycle.Event.ON_START -> {
                    viewModel.setFocused(true)
                    viewModel.setForeground(true)
                }
                Lifecycle.Event.ON_STOP -> {
                    viewModel.setForeground(false)
                    viewModel.setFocused(false)
                }
                else -> Unit
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        if (!lifecycleOwner.lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)) {
            viewModel.setFocused(false)
            viewModel.setForeground(false)
        }
        onDispose {
            viewModel.setFocused(false)
            lifecycleOwner.lifecycle.removeObserver(observer)
        }
    }

    BackHandler(enabled = onClose != null || !state.controlsVisible) {
        if (!state.controlsVisible) viewModel.toggleControls() else onClose?.invoke()
    }

    Box(modifier = modifier.fillMaxSize().background(colors.screen)) {
        Column(modifier = Modifier.fillMaxSize()) {
            Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
                DeviceStreamPane(state = state, viewModel = viewModel, onRetryLoad = onRetryLoad)
                DeviceStreamBanners(
                    state = state,
                    includeBottomInset = !state.isViewOnly,
                    modifier = Modifier.align(Alignment.BottomCenter),
                )
            }
            if (state.isViewOnly) {
                deviceLiveAccessMessage(DeviceLiveAccess.VIEW)?.let { DeviceViewOnlyBanner(it.resolve()) }
            }
        }
        DevicePreviewControlsLayer(state = state, viewModel = viewModel, onClose = onClose)
    }
}

@Composable
private fun DevicePreviewControlsLayer(
    state: DevicePreviewUiState,
    viewModel: DevicePreviewViewModel,
    onClose: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    val topBarInsets = WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal)

    Box(modifier = Modifier.fillMaxSize(), contentAlignment = Alignment.TopCenter) {
        if (state.controlsVisible) {
            if (state.inputConnected) {
                val hideControlsLabel = stringResource(R.string.w11f_device_hide_controls)
                Box(
                    modifier = Modifier
                        .fillMaxSize()
                        .background(colors.terminalCanvas.copy(alpha = ControlsScrimAlpha))
                        .semantics {
                            contentDescription = hideControlsLabel
                            role = Role.Button
                        }
                        .clickable(
                            interactionSource = remember { MutableInteractionSource() },
                            indication = null,
                            onClick = viewModel::toggleControls,
                        ),
                )
            }
            DevicePreviewFloatingBar(
                modifier = Modifier
                    .windowInsetsPadding(topBarInsets)
                    .padding(start = FloatingBarEdgePadding, top = FloatingBarEdgePadding, end = FloatingBarEdgePadding)
                    .fillMaxWidth(),
                fillWidth = true,
            ) {
                if (onClose != null) {
                    DevicePreviewBarButton(Icons.Rounded.Close, stringResource(R.string.w11f_device_close_preview), enabled = true, onClick = onClose)
                }
                Text(
                    text = state.selected?.displayName?.resolve() ?: stringResource(R.string.w11f_device_devices),
                    modifier = Modifier
                        .weight(1f)
                        .padding(start = if (onClose == null) 12.dp else 4.dp, end = 4.dp)
                        .semantics { heading() },
                    textAlign = TextAlign.Center,
                    fontSize = 17.sp,
                    lineHeight = 22.sp,
                    fontWeight = FontWeight.Medium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                DevicePreviewBarButton(
                    icon = Icons.Rounded.Home,
                    contentDescription = stringResource(R.string.w11f_device_home),
                    enabled = state.canControl,
                    onClick = { viewModel.pressButton(DeviceHardwareButton.HOME) },
                )
                DeviceOptions(state = state, viewModel = viewModel)
            }
        } else {
            DevicePreviewFloatingBar(
                modifier = Modifier.windowInsetsPadding(topBarInsets).padding(top = FloatingBarEdgePadding),
                fillWidth = false,
            ) {
                if (onClose != null) {
                    DevicePreviewBarButton(Icons.Rounded.Close, stringResource(R.string.w11f_device_close_preview), enabled = true, onClick = onClose)
                }
                DevicePreviewBarButton(
                    icon = Icons.Rounded.KeyboardArrowDown,
                    contentDescription = stringResource(R.string.w11f_device_show_controls),
                    enabled = true,
                    onClick = viewModel::toggleControls,
                )
            }
        }
    }
}

@Composable
private fun DevicePreviewFloatingBar(
    modifier: Modifier = Modifier,
    fillWidth: Boolean,
    content: @Composable RowScope.() -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        modifier = modifier,
        shape = CircleShape,
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        shadowElevation = FloatingBarElevation,
    ) {
        Row(
            modifier = (if (fillWidth) Modifier.fillMaxWidth() else Modifier).padding(FloatingBarInset),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(GoatTokens.HeaderActionGap),
            content = content,
        )
    }
}

@Composable
private fun DevicePreviewBarButton(
    icon: ImageVector,
    contentDescription: String,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        onClick = onClick,
        enabled = enabled,
        shape = CircleShape,
        color = colors.groupedCard,
        modifier = Modifier.size(GoatTokens.MinTouchTarget).semantics { role = Role.Button },
    ) {
        Box(contentAlignment = Alignment.Center) {
            Icon(
                imageVector = icon,
                contentDescription = contentDescription,
                tint = if (enabled) colors.foreground else colors.foregroundTertiary,
                modifier = Modifier.size(BarIconSize),
            )
        }
    }
}

@Composable
private fun DeviceOptions(state: DevicePreviewUiState, viewModel: DevicePreviewViewModel) {
    var expanded by remember { mutableStateOf(false) }
    val colors = GoatTheme.colors
    val capabilities = state.selected?.capabilities

    Box {
        DevicePreviewBarButton(
            Icons.Rounded.MoreHoriz,
            stringResource(R.string.w11f_device_options),
            enabled = true,
        ) { expanded = true }
        DropdownMenu(
            expanded = expanded,
            onDismissRequest = { expanded = false },
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            containerColor = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        ) {
            if (state.previews.size > 1) {
                Text(
                    text = stringResource(R.string.w11f_device_devices),
                    fontSize = 12.sp,
                    lineHeight = 16.sp,
                    fontWeight = FontWeight.Medium,
                    color = colors.foregroundMuted,
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
                )
                state.previews.forEach { preview ->
                    DevicePickerMenuItem(
                        preview = preview,
                        selected = preview.key == state.selected?.key,
                        onClick = {
                            expanded = false
                            viewModel.selectDevice(preview.key)
                        },
                    )
                }
                HorizontalDivider(color = colors.divider)
            }
            if (capabilities?.canBack == true) {
                DeviceMenuItem(
                    stringResource(R.string.w11f_device_back),
                    Icons.AutoMirrored.Rounded.ArrowBack,
                    state.canControl,
                ) {
                    expanded = false
                    viewModel.pressButton(DeviceHardwareButton.BACK)
                }
            }
            DeviceMenuItem(
                stringResource(R.string.w11f_device_app_switcher),
                Icons.Rounded.FilterNone,
                state.canControl,
            ) {
                expanded = false
                viewModel.pressButton(DeviceHardwareButton.APP_SWITCHER)
            }
            if (capabilities?.canRotate == true) {
                DeviceMenuItem(
                    stringResource(R.string.w11f_device_rotate),
                    Icons.Rounded.RotateRight,
                    state.canControl,
                ) {
                    expanded = false
                    viewModel.pressButton(DeviceHardwareButton.ROTATE)
                }
            }
            if (capabilities?.canShutdown == true) {
                HorizontalDivider(color = colors.divider)
                DeviceMenuItem(
                    label = stringResource(
                        if (state.shuttingDown) R.string.w11f_device_shutting_down else R.string.w11f_device_shut_down,
                    ),
                    icon = Icons.Rounded.PowerSettingsNew,
                    enabled = !state.shuttingDown && !state.isViewOnly && state.blockReason == null,
                ) {
                    expanded = false
                    viewModel.shutdown()
                }
            }
        }
    }
}

@Composable
private fun DevicePickerMenuItem(preview: DevicePreview, selected: Boolean, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    val displayName = preview.displayName.resolve()
    DropdownMenuItem(
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    text = displayName,
                    fontSize = 15.sp,
                    lineHeight = 20.sp,
                    fontWeight = FontWeight.Medium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (preview.description.isNotEmpty()) {
                    Text(
                        text = preview.description,
                        fontSize = 13.sp,
                        lineHeight = 18.sp,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        },
        trailingIcon = if (selected) {
            { Icon(Icons.Rounded.Check, contentDescription = null, tint = colors.foreground, modifier = Modifier.size(BarIconSize)) }
        } else {
            null
        },
        onClick = onClick,
        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget).semantics { contentDescription = displayName },
    )
}

@Composable
private fun DeviceMenuItem(label: String, icon: ImageVector, enabled: Boolean, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    val contentTint = if (enabled) colors.foreground else colors.foregroundTertiary
    DropdownMenuItem(
        text = {
            Text(
                text = label,
                fontSize = 15.sp,
                lineHeight = 20.sp,
                color = contentTint,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        },
        leadingIcon = { Icon(icon, contentDescription = null, tint = contentTint, modifier = Modifier.size(BarIconSize)) },
        onClick = onClick,
        enabled = enabled,
        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget).semantics { contentDescription = label },
    )
}

@Composable
private fun DeviceStreamPane(
    state: DevicePreviewUiState,
    viewModel: DevicePreviewViewModel,
    onRetryLoad: () -> Unit,
) {
    val colors = GoatTheme.colors
    val blockReason = state.blockReason
    val loadError = state.loadError?.takeIf { it.isNotBlank() }
    Box(modifier = Modifier.fillMaxSize().background(colors.screen), contentAlignment = Alignment.Center) {
        when {
            blockReason != null -> DevicePrivacyCurtain(message = blockReason.resolve())
            // RN DevicePreviewRouteScreen.tsx:322-330: device-list load failure with selectable message and Retry.
            state.selected == null && loadError != null -> DeviceLoadErrorState(message = loadError, onRetry = onRetryLoad)
            !state.isFocused || !state.isForeground -> Unit
            state.selected == null -> {
                CircularProgressIndicator(modifier = Modifier.size(24.dp), color = colors.foreground, strokeWidth = 2.dp)
            }
            state.isStreamMounted && state.frame == null -> {
                Column(
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(16.dp),
                    modifier = Modifier.padding(horizontal = 24.dp).semantics(mergeDescendants = true) {},
                ) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(24.dp).clearAndSetSemantics { },
                        color = colors.foreground,
                        strokeWidth = 2.dp,
                    )
                    Text(
                        text = stringResource(R.string.w11f_device_connecting),
                        fontSize = 13.sp,
                        lineHeight = 18.sp,
                        color = colors.foregroundMuted,
                        textAlign = TextAlign.Center,
                    )
                }
            }
            state.selected != null && state.frame != null -> {
                state.selected?.let { selectedPreview ->
                    DeviceFrame(
                        state = state,
                        label = selectedPreview.screenLabel.resolve(),
                        physical = selectedPreview.capabilities.isPhysicalIos,
                        viewModel = viewModel,
                    )
                }
            }
        }
    }
}

@Composable
private fun DeviceLoadErrorState(message: String, onRetry: () -> Unit) {
    val colors = GoatTheme.colors
    Column(
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(16.dp),
        modifier = Modifier.fillMaxWidth().padding(horizontal = 24.dp),
    ) {
        SelectionContainer {
            Text(
                text = message,
                fontSize = 14.sp,
                lineHeight = 20.sp,
                color = colors.foregroundMuted,
                textAlign = TextAlign.Center,
                modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
            )
        }
        val retryLabel = stringResource(R.string.w11f_device_retry)
        Surface(
            onClick = onRetry,
            shape = CircleShape,
            color = colors.secondarySurface,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = Modifier
                .defaultMinSize(minWidth = GoatTokens.MinTouchTarget, minHeight = GoatTokens.MinTouchTarget)
                .semantics {
                    role = Role.Button
                    contentDescription = retryLabel
                },
        ) {
            Box(
                modifier = Modifier.padding(horizontal = 20.dp, vertical = 12.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = retryLabel,
                    fontSize = 14.sp,
                    lineHeight = 20.sp,
                    fontWeight = FontWeight.Medium,
                    color = colors.onSecondarySurface,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

@Composable
private fun DevicePrivacyCurtain(message: String) {
    val colors = GoatTheme.colors
    Box(
        modifier = Modifier.fillMaxSize().padding(horizontal = 24.dp).semantics { liveRegion = LiveRegionMode.Polite },
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = message,
            fontSize = 13.sp,
            lineHeight = 18.sp,
            color = colors.foregroundMuted,
            textAlign = TextAlign.Center,
        )
    }
}

@Composable
private fun DeviceStreamBanners(
    state: DevicePreviewUiState,
    includeBottomInset: Boolean,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val errorMessage = state.errorMessage
    val showReconnecting = state.selected != null && state.frame != null && !state.inputConnected
    if (errorMessage == null && !showReconnecting) return

    val insetSides = if (includeBottomInset) WindowInsetsSides.Bottom + WindowInsetsSides.Horizontal else WindowInsetsSides.Horizontal
    Column(
        modifier = modifier
            .fillMaxWidth()
            .windowInsetsPadding(WindowInsets.safeDrawing.only(insetSides))
            .padding(horizontal = FloatingBarEdgePadding, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (errorMessage != null) GoatFeedbackBanner(message = errorMessage.resolve(), isWarning = true)
        if (showReconnecting) {
            Surface(
                shape = RoundedCornerShape(BannerCornerRadius),
                color = colors.groupedCard,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                modifier = Modifier.fillMaxWidth().semantics { liveRegion = LiveRegionMode.Polite },
            ) {
                Text(
                    text = stringResource(R.string.w11f_device_reconnecting_controls),
                    fontSize = 13.sp,
                    lineHeight = 18.sp,
                    color = colors.foregroundMuted,
                    textAlign = TextAlign.Center,
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp),
                )
            }
        }
    }
}

@Composable
private fun DeviceViewOnlyBanner(message: String) {
    val colors = GoatTheme.colors
    Column(modifier = Modifier.fillMaxWidth().background(colors.card)) {
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.border)
        Text(
            text = message,
            fontSize = 12.sp,
            lineHeight = 16.sp,
            color = colors.foregroundMuted,
            modifier = Modifier
                .fillMaxWidth()
                .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Bottom + WindowInsetsSides.Horizontal))
                .padding(horizontal = 12.dp, vertical = 8.dp),
        )
    }
}
