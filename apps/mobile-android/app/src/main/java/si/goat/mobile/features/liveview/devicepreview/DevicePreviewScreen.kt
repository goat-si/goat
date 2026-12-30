package si.goat.mobile.features.liveview.devicepreview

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
import androidx.compose.foundation.layout.displayCutoutPadding
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Home
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.testTag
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
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.features.liveview.overlay.resolve
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

private val FloatingBarInset: Dp = 4.dp
private val FloatingBarEdgePadding: Dp = 12.dp
private val FloatingBarElevation: Dp = 8.dp
private val BarIconSize: Dp = 18.dp
private val BannerCornerRadius: Dp = 10.dp
private const val ControlsScrimAlpha: Float = 0.30f

internal const val DEVICE_PREVIEW_EXPANDED_BAR_TAG: String = "device_preview_floating_bar_expanded"
internal const val DEVICE_PREVIEW_COLLAPSED_BAR_TAG: String = "device_preview_floating_bar_collapsed"

/**
 * Full-screen floating control bar safe-area insets: applies BOTH [statusBarsPadding] AND
 * [displayCutoutPadding] before edge margins so punch-hole cameras and notches never overlap
 * Close/Back/Home/Options controls in portrait or landscape, in both expanded and collapsed states.
 */
internal fun Modifier.devicePreviewFloatingBarInsets(): Modifier = this
    .statusBarsPadding()
    .displayCutoutPadding()
    .padding(
        start = FloatingBarEdgePadding,
        top = FloatingBarEdgePadding,
        end = FloatingBarEdgePadding,
    )

@Composable
fun DevicePreviewScreen(
    viewModel: DevicePreviewViewModel,
    onClose: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
    onRetryLoad: () -> Unit = {},
    isFocused: Boolean = true,
    embedded: Boolean = false,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val lifecycleOwner = LocalLifecycleOwner.current
    val colors = GoatTheme.colors

    DisposableEffect(lifecycleOwner, viewModel, isFocused) {
        fun syncLifecycle() {
            val current = lifecycleOwner.lifecycle.currentState
            viewModel.setForeground(current.isAtLeast(Lifecycle.State.STARTED))
            viewModel.setFocused(isFocused && current.isAtLeast(Lifecycle.State.RESUMED))
        }
        val observer = LifecycleEventObserver { _, _ -> syncLifecycle() }
        lifecycleOwner.lifecycle.addObserver(observer)
        syncLifecycle()
        onDispose {
            viewModel.setFocused(false)
            lifecycleOwner.lifecycle.removeObserver(observer)
        }
    }

    // RN DevicePreviewRouteScreen.tsx:135-145: toggle fullscreen controls on shake while focused & foreground.
    DevicePreviewShakeEffect(
        enabled = isFocused && state.isFocused && state.isForeground && !embedded,
        onShake = viewModel::toggleControls,
    )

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

    if (state.showToolVersionsDialog) {
        DeviceToolVersionsDialog(
            report = state.toolVersionsReport,
            onDismiss = viewModel::dismissToolVersions,
        )
    }
}

@Composable
private fun DevicePreviewControlsLayer(
    state: DevicePreviewUiState,
    viewModel: DevicePreviewViewModel,
    onClose: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    val canBack = state.selected?.capabilities?.canBack == true

    Box(modifier = Modifier.fillMaxSize(), contentAlignment = Alignment.TopCenter) {
        if (state.controlsVisible && state.inputConnected) {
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
        // Keep the safe-area container mounted across expanded <-> collapsed transitions so
        // WindowInsetsHolder stays subscribed to BOTH statusBars and displayCutout without resetting.
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .devicePreviewFloatingBarInsets(),
            contentAlignment = Alignment.TopCenter,
        ) {
            if (state.controlsVisible) {
                DevicePreviewFloatingBar(
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag(DEVICE_PREVIEW_EXPANDED_BAR_TAG),
                    fillWidth = true,
                ) {
                    if (onClose != null) {
                        DevicePreviewBarButton(Icons.Rounded.KeyboardArrowDown, stringResource(R.string.w11f_device_close_preview), enabled = true, onClick = onClose)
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
                    if (canBack) {
                        DevicePreviewBarButton(
                            icon = Icons.AutoMirrored.Rounded.ArrowBack,
                            contentDescription = stringResource(R.string.w11f_device_back),
                            enabled = state.canControl,
                            onClick = { viewModel.pressButton(DeviceHardwareButton.BACK) },
                        )
                    }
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
                    modifier = Modifier.testTag(DEVICE_PREVIEW_COLLAPSED_BAR_TAG),
                    fillWidth = false,
                ) {
                    if (onClose != null) {
                        DevicePreviewBarButton(Icons.Rounded.KeyboardArrowDown, stringResource(R.string.w11f_device_close_preview), enabled = true, onClick = onClose)
                    }
                    DevicePreviewBarButton(
                        icon = Icons.Rounded.MoreHoriz,
                        contentDescription = stringResource(R.string.w11f_device_show_controls),
                        enabled = true,
                        onClick = viewModel::toggleControls,
                    )
                }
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
internal fun DevicePreviewBarButton(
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
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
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
private fun DeviceStreamPane(
    state: DevicePreviewUiState,
    viewModel: DevicePreviewViewModel,
    onRetryLoad: () -> Unit,
) {
    val colors = GoatTheme.colors
    val blockReason = state.blockReason
    val loadError = state.loadError?.resolve()?.takeIf { it.isNotBlank() }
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
        GoatSelectionContainer {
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
