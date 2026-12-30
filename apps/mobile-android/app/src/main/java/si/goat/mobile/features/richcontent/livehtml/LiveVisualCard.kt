package si.goat.mobile.features.richcontent.livehtml

import android.content.Context
import android.content.res.Resources
import android.provider.Settings
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.OpenInFull
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatHairline
import si.goat.mobile.designsystem.components.goatFloatingSurface
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.features.richcontent.Wave2LiveHtmlSurface

private val LIVE_VISUAL_CARD_SHAPE = RoundedCornerShape(14.dp)
private val LIVE_VISUAL_BANNER_BUTTON_SHAPE = RoundedCornerShape(10.dp)
private const val LIVE_VISUAL_SHEET_SCRIM_ALPHA = 0.22f

internal fun resolveLiveVisualTitle(title: String?, defaultTitle: String): String =
    title?.trim()?.takeIf { it.isNotEmpty() } ?: defaultTitle

internal fun resolveLiveVisualTitle(title: String?, resources: Resources): String =
    resolveLiveVisualTitle(title, resources.getString(R.string.rich_live_visual_default_title))

internal fun formatLiveVisualHeaderText(
    resolvedTitle: String,
    mode: LiveVisualMode,
    resources: Resources,
): String = if (mode == LiveVisualMode.WIDE) {
    resources.getString(R.string.rich_live_visual_wide_header, resolvedTitle)
} else {
    resolvedTitle
}

internal fun liveVisualExpandContentDescription(resolvedTitle: String, resources: Resources): String =
    resources.getString(R.string.rich_live_visual_expand_a11y, resolvedTitle)

internal fun liveVisualRestoreContentDescription(resolvedTitle: String, resources: Resources): String =
    resources.getString(R.string.rich_live_visual_restore_a11y, resolvedTitle)

internal fun liveVisualCloseContentDescription(resolvedTitle: String, resources: Resources): String =
    resources.getString(R.string.rich_live_visual_close_a11y, resolvedTitle)

internal fun formatLiveVisualErrorMessage(message: String, resources: Resources): String =
    resources.getString(R.string.rich_live_visual_error, message)

internal fun readSystemReducedMotion(context: Context): Boolean = runCatching {
    Settings.Global.getFloat(
        context.contentResolver,
        Settings.Global.ANIMATOR_DURATION_SCALE,
        1f,
    ) == 0f
}.getOrDefault(false)

/**
 * Sandboxed live-HTML visual card with streaming DOM diffing, LRU WebView pool restoration,
 * runtime error banner with optional 1-click Fix, and full-screen expand page sheet.
 * Ported from `apps/mobile/src/features/threads/LiveVisualWebView.tsx:LiveVisualWebView`.
 */
@Composable
fun LiveVisualCard(
    id: String,
    html: String,
    isFinal: Boolean,
    modifier: Modifier = Modifier,
    mode: LiveVisualMode = LiveVisualMode.INLINE,
    compact: Boolean = false,
    title: String? = null,
    initialHeightDp: Int? = null,
    surface: Wave2LiveHtmlSurface = Wave2LiveHtmlSurface.INLINE_FRAGMENT,
    onRequestFix: ((String) -> Unit)? = null,
    onFollowUp: ((String, String?) -> Unit)? = null,
) {
    LiveVisualCardInternal(
        id = id,
        html = html,
        isFinal = isFinal,
        modifier = modifier,
        mode = mode,
        compact = compact,
        title = title,
        initialHeightDp = initialHeightDp,
        surface = surface,
        onRequestFix = onRequestFix,
        onFollowUp = onFollowUp,
        pool = mobileWidgetWebViewLru,
        visibleOverride = null,
    )
}

@Composable
internal fun LiveVisualCardInternal(
    id: String,
    html: String,
    isFinal: Boolean,
    modifier: Modifier = Modifier,
    mode: LiveVisualMode = LiveVisualMode.INLINE,
    compact: Boolean = false,
    title: String? = null,
    initialHeightDp: Int? = null,
    surface: Wave2LiveHtmlSurface = Wave2LiveHtmlSurface.INLINE_FRAGMENT,
    onRequestFix: ((String) -> Unit)? = null,
    onFollowUp: ((String, String?) -> Unit)? = null,
    pool: WidgetWebViewLruPool = mobileWidgetWebViewLru,
    visibleOverride: Boolean? = null,
    surfaceRenderer: (@Composable (
        fullscreen: Boolean,
        visible: Boolean,
        theme: MobileHtmlRenderTheme,
        onReady: ((Int) -> Unit)?,
        onHeightChange: ((Int, Boolean) -> Unit)?,
        onError: (LiveVisualRuntimeError) -> Unit,
    ) -> Unit)? = null,
) {
    val context = LocalContext.current
    val colors = GoatTheme.colors
    if (remember(html, surface) { exceedsLiveVisualLimit(html, surface.maxBytes) }) {
        LiveVisualTooLargeCard(html = html, title = resolveLiveVisualTitle(title, context.resources), maxBytes = surface.maxBytes, modifier = modifier)
        return
    }
    val density = LocalDensity.current
    val layoutDirection = LocalLayoutDirection.current
    val safeDrawing = WindowInsets.safeDrawing
    val scope = rememberCoroutineScope()

    val reducedMotion = remember(context) { readSystemReducedMotion(context) }
    val safeAreaInsets = LiveVisualSafeAreaInsets(
        top = with(density) { safeDrawing.getTop(density).toDp().value.toInt() },
        right = with(density) { safeDrawing.getRight(density, layoutDirection).toDp().value.toInt() },
        bottom = with(density) { safeDrawing.getBottom(density).toDp().value.toInt() },
        left = with(density) { safeDrawing.getLeft(density, layoutDirection).toDp().value.toInt() },
    )
    val inlineTheme = remember(colors, density.fontScale, reducedMotion) {
        mobileHtmlRenderTheme(
            colors = colors,
            fontScale = density.fontScale,
            reducedMotion = reducedMotion,
        )
    }
    val fullscreenTheme = remember(colors, density.fontScale, reducedMotion, safeAreaInsets) {
        mobileHtmlRenderTheme(
            colors = colors,
            fontScale = density.fontScale,
            reducedMotion = reducedMotion,
            safeAreaInsets = safeAreaInsets,
        )
    }

    val feedVisibility = LocalThreadWidgetVisibility.current
    val effectiveVisible = visibleOverride ?: (feedVisibility?.visible ?: true)
    val sizeVisible = feedVisibility?.sizeVisible

    val resolvedInitialHeight = clampLiveVisualHeight(initialHeightDp ?: LIVE_VISUAL_DEFAULT_HEIGHT)
    var fullscreenOpen by remember(id) { mutableStateOf(false) }
    var runtimeError by remember(id) { mutableStateOf<LiveVisualRuntimeError?>(null) }
    var measuredHeight by remember(id, pool) {
        mutableIntStateOf(
            pool.getCachedHeight(id)
                ?: getCachedWidgetHeight(id)
                ?: resolvedInitialHeight,
        )
    }

    val heightController = remember(id, pool, scope) {
        LiveVisualHeightController(
            id = id,
            pool = pool,
            scope = scope,
            initialHeight = resolvedInitialHeight,
            onHeightCommitted = { measuredHeight = it },
        )
    }

    DisposableEffect(heightController) {
        onDispose { heightController.dispose() }
    }

    val active = rememberWidgetWebViewSlot(
        id = id,
        visible = effectiveVisible && !fullscreenOpen,
        streaming = !isFinal && !fullscreenOpen,
        sizeVisible = sizeVisible,
        pool = pool,
    )

    val resolvedTitle = resolveLiveVisualTitle(title, context.resources)

    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(vertical = 8.dp),
    ) {
        LiveVisualCardHeader(
            resolvedTitle = resolvedTitle,
            mode = mode,
            onExpand = { fullscreenOpen = true },
        )

        Spacer(modifier = Modifier.height(4.dp))

        Box(
            modifier = Modifier
                .fillMaxWidth()
                .height(measuredHeight.dp)
                .clip(LIVE_VISUAL_CARD_SHAPE)
                .background(colors.card, LIVE_VISUAL_CARD_SHAPE)
                .border(GoatTokens.BorderWidth, colors.border, LIVE_VISUAL_CARD_SHAPE),
        ) {
            if (active) {
                key(id) {
                    if (surfaceRenderer != null) {
                        surfaceRenderer(
                            false,
                            effectiveVisible && active,
                            inlineTheme,
                            { h -> heightController.onReadyHeight(h.toDouble(), isFinal) },
                            { h, fin -> heightController.onMeasuredHeight(h.toDouble(), fin) },
                            { err -> runtimeError = err },
                        )
                    } else {
                        LiveVisualWebViewSurface(
                            html = html,
                            isFinal = isFinal,
                            title = resolvedTitle,
                            theme = inlineTheme,
                            fullscreen = false,
                            compact = compact,
                            visible = effectiveVisible && active,
                            surface = surface,
                            onReady = { h -> heightController.onReadyHeight(h.toDouble(), isFinal) },
                            onHeightChange = { h, fin -> heightController.onMeasuredHeight(h.toDouble(), fin) },
                            onError = { err -> runtimeError = err },
                            onFollowUp = onFollowUp,
                        )
                    }
                }
            } else {
                LiveVisualRestorePlaceholder(
                    resolvedTitle = resolvedTitle,
                    onRestore = { pool.touchSlot(id) },
                )
            }
        }

        val currentError = runtimeError
        if (currentError != null) {
            Spacer(modifier = Modifier.height(6.dp))
            LiveVisualErrorBanner(
                errorMessage = currentError.message,
                onRequestFix = onRequestFix,
                onDismiss = { runtimeError = null },
            )
        }
    }

    if (fullscreenOpen) {
        LiveVisualFullscreenDialog(
            resolvedTitle = resolvedTitle,
            onDismiss = {
                fullscreenOpen = false
                if (effectiveVisible) {
                    // Rehydrate inline WebView immediately on collapse without 120ms scroll debounce stall.
                    pool.touchSlot(id)
                }
            },
        ) {
            key(id) {
                if (surfaceRenderer != null) {
                    surfaceRenderer(
                        true,
                        true,
                        fullscreenTheme,
                        null,
                        null,
                        { err -> runtimeError = err },
                    )
                } else {
                    LiveVisualWebViewSurface(
                        html = html,
                        isFinal = isFinal,
                        title = resolvedTitle,
                        theme = fullscreenTheme,
                        fullscreen = true,
                        compact = compact,
                        visible = true,
                        surface = surface,
                        onError = { err -> runtimeError = err },
                        onFollowUp = onFollowUp,
                    )
                }
            }
        }
    }
}

@Composable
internal fun LiveVisualCardHeader(
    resolvedTitle: String,
    mode: LiveVisualMode,
    onExpand: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val resources = LocalContext.current.resources
    val headerText = formatLiveVisualHeaderText(resolvedTitle, mode, resources)
    val expandDescription = liveVisualExpandContentDescription(resolvedTitle, resources)

    Row(
        modifier = modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(
            text = headerText,
            style = GoatType.Caption,
            color = colors.foregroundMuted,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        val expandInteraction = remember { MutableInteractionSource() }
        Box(
            modifier = Modifier
                .size(GoatLayout.MinTouchTarget)
                .semantics {
                    role = Role.Button
                    contentDescription = expandDescription
                }
                .clickable(
                    interactionSource = expandInteraction,
                    indication = ripple(bounded = false, radius = GoatLayout.MinTouchTarget / 2),
                    onClick = onExpand,
                ),
            contentAlignment = Alignment.Center,
        ) {
            Box(
                modifier = Modifier
                    .size(GoatLayout.HeaderActionButtonSize)
                    .goatFloatingSurface(colors = colors, shape = CircleShape),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Rounded.OpenInFull,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(15.dp),
                )
            }
        }
    }
}

@Composable
internal fun LiveVisualRestorePlaceholder(
    resolvedTitle: String,
    onRestore: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val restoreDescription = liveVisualRestoreContentDescription(resolvedTitle, LocalContext.current.resources)

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.card)
            .semantics(mergeDescendants = true) {
                role = Role.Button
                contentDescription = restoreDescription
            }
            .clickable(onClick = onRestore)
            .padding(horizontal = 16.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp, Alignment.CenterVertically),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Text(
            text = resolvedTitle,
            style = MaterialTheme.typography.labelLarge,
            color = colors.foreground,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Text(
            text = stringResource(R.string.rich_live_visual_restore_hint),
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
        )
    }
}

@Composable
internal fun LiveVisualErrorBanner(
    errorMessage: String,
    onRequestFix: ((String) -> Unit)?,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val resources = LocalContext.current.resources
    val fixA11y = stringResource(R.string.rich_live_visual_fix_a11y)
    val dismissA11y = stringResource(R.string.rich_live_visual_dismiss_a11y)
    Row(
        modifier = modifier
            .fillMaxWidth()
            .clip(LIVE_VISUAL_CARD_SHAPE)
            .background(colors.dangerSurface)
            .border(GoatTokens.BorderWidth, colors.dangerBorder, LIVE_VISUAL_CARD_SHAPE)
            .semantics { liveRegion = LiveRegionMode.Polite }
            .padding(horizontal = 12.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(
            text = formatLiveVisualErrorMessage(errorMessage, resources),
            style = MaterialTheme.typography.bodySmall,
            color = colors.danger,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            if (onRequestFix != null) {
                Box(
                    modifier = Modifier
                        .sizeIn(minWidth = GoatLayout.MinTouchTarget, minHeight = GoatLayout.MinTouchTarget)
                        .clip(LIVE_VISUAL_BANNER_BUTTON_SHAPE)
                        .semantics {
                            role = Role.Button
                            contentDescription = fixA11y
                        }
                        .clickable(onClick = { onRequestFix(errorMessage) }),
                    contentAlignment = Alignment.Center,
                ) {
                    Box(
                        modifier = Modifier
                            .heightIn(min = 36.dp)
                            .clip(LIVE_VISUAL_BANNER_BUTTON_SHAPE)
                            .background(colors.primary, LIVE_VISUAL_BANNER_BUTTON_SHAPE)
                            .padding(horizontal = 12.dp, vertical = 6.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = stringResource(R.string.rich_live_visual_fix),
                            style = GoatType.Pill,
                            color = colors.onPrimary,
                        )
                    }
                }
            }
            Box(
                modifier = Modifier
                    .sizeIn(minWidth = GoatLayout.MinTouchTarget, minHeight = GoatLayout.MinTouchTarget)
                    .clip(LIVE_VISUAL_BANNER_BUTTON_SHAPE)
                    .semantics {
                        role = Role.Button
                        contentDescription = dismissA11y
                    }
                    .clickable(onClick = onDismiss),
                contentAlignment = Alignment.Center,
            ) {
                Box(
                    modifier = Modifier
                        .heightIn(min = 36.dp)
                        .clip(LIVE_VISUAL_BANNER_BUTTON_SHAPE)
                        .background(colors.card, LIVE_VISUAL_BANNER_BUTTON_SHAPE)
                        .border(GoatTokens.BorderWidth, colors.border, LIVE_VISUAL_BANNER_BUTTON_SHAPE)
                        .padding(horizontal = 12.dp, vertical = 6.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = stringResource(R.string.action_dismiss),
                        style = GoatType.Pill,
                        color = colors.foreground,
                    )
                }
            }
        }
    }
}

@Composable
internal fun LiveVisualFullscreenDialog(
    resolvedTitle: String,
    onDismiss: () -> Unit,
    content: @Composable () -> Unit,
) {
    val colors = GoatTheme.colors
    val closeDescription = liveVisualCloseContentDescription(resolvedTitle, LocalContext.current.resources)
    val sheetShape = RoundedCornerShape(topStart = GoatRadius.Sheet, topEnd = GoatRadius.Sheet)

    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(
            usePlatformDefaultWidth = false,
            decorFitsSystemWindows = false,
        ),
    ) {
        BackHandler(onBack = onDismiss)
        Box(
            modifier = Modifier
                .fillMaxSize()
                .background(Color.Black.copy(alpha = LIVE_VISUAL_SHEET_SCRIM_ALPHA))
                .statusBarsPadding()
                .padding(top = 6.dp),
        ) {
            Surface(
                modifier = Modifier.fillMaxSize(),
                shape = sheetShape,
                color = colors.screen,
            ) {
                Column(
                    modifier = Modifier
                        .fillMaxSize()
                        .navigationBarsPadding(),
                ) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = GoatLayout.HeaderHeight)
                            .padding(start = 16.dp, end = 12.dp, top = 8.dp, bottom = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Text(
                            text = resolvedTitle,
                            style = GoatType.HeaderTitle,
                            color = colors.foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier
                                .weight(1f)
                                .semantics { heading() },
                        )
                        Box(
                            modifier = Modifier
                                .sizeIn(
                                    minWidth = GoatLayout.MinTouchTarget,
                                    minHeight = GoatLayout.MinTouchTarget,
                                )
                                .clip(CircleShape)
                                .semantics {
                                    role = Role.Button
                                    contentDescription = closeDescription
                                }
                                .clickable(onClick = onDismiss),
                            contentAlignment = Alignment.Center,
                        ) {
                            Box(
                                modifier = Modifier
                                    .heightIn(min = GoatLayout.HeaderActionButtonSize)
                                    .clip(CircleShape)
                                    .background(colors.card, CircleShape)
                                    .border(GoatTokens.BorderWidth, colors.border, CircleShape)
                                    .padding(horizontal = 16.dp, vertical = 8.dp),
                                contentAlignment = Alignment.Center,
                            ) {
                                Text(
                                    text = stringResource(R.string.action_done),
                                    style = GoatType.Pill,
                                    color = colors.foreground,
                                )
                            }
                        }
                    }
                    GoatHairline()
                    Box(
                        modifier = Modifier
                            .weight(1f)
                            .fillMaxWidth(),
                    ) {
                        content()
                    }
                }
            }
        }
    }
}
