package si.goat.mobile.features.adaptive

import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ViewSidebar
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.OpenInFull
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.composed
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import kotlin.math.max
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatHeaderCircleButton
import si.goat.mobile.navigation.LocalGoatEntryKey

/**
 * Keeps the workspace in one half of a separating horizontal fold (RN AdaptiveWorkspaceLayout.tsx:860 and the
 * band's SafeAreaInsetsContext, lib/adaptive-viewport.ts:614-628): the band's padding moves the content, and the
 * system bar insets it covers are consumed, so the content inside sees only band.safeTop and band.safeBottom.
 */
fun Modifier.foldBand(band: FoldWorkspaceBand?): Modifier {
    if (band == null) return this
    val covered = PaddingValues(top = band.paddingTop.dp, bottom = band.paddingBottom.dp)
    return padding(covered).consumeWindowInsets(covered)
}

/**
 * Keeps compact/overlay content on one side of a separating vertical hinge in book or dual-screen
 * posture (`U-P0-8` / `U-P2-3`) using physical left/right coordinates (`PaddingValues.Absolute`)
 * so RTL locales never mirror the hinge offset onto the wrong side of the crease.
 */
fun Modifier.verticalFoldAvoidance(
    hinge: FoldRect?,
    windowWidthDp: Float,
): Modifier {
    if (hinge == null || windowWidthDp <= 0f) return this
    val span = deriveOverlaySpan(windowWidthDp, hinge)
    val leftPad = max(0f, span.left)
    val rightPad = max(0f, windowWidthDp - (span.left + span.width))
    if (leftPad <= 0f && rightPad <= 0f) return this
    val covered = PaddingValues.Absolute(left = leftPad.dp, right = rightPad.dp)
    return padding(covered).consumeWindowInsets(covered)
}

/**
 * Applies full foldable hinge posture avoidance for a compact workspace shell: horizontal tabletop
 * band via [foldBand] plus vertical book/dual-screen crease avoidance via [verticalFoldAvoidance].
 */
fun Modifier.foldPostureAware(
    panes: AdaptiveWorkspacePanes,
    windowWidthDp: Float,
): Modifier = this
    .foldBand(panes.foldBand)
    .then(
        if (!panes.usesSplitView && panes.separatingVerticalFold != null) {
            Modifier.verticalFoldAvoidance(panes.separatingVerticalFold, windowWidthDp)
        } else {
            Modifier
        },
    )

/**
 * Tracks focus on a composer text field via a per-field token so animated route transitions never
 * let an outgoing screen's disposal clear an incoming composer's focus state. Focus never auto-collapses
 * the expanded-screen sidebar.
 */
fun Modifier.adaptiveComposerInput(): Modifier = composed {
    val controller = LocalAdaptiveWorkspace.current
    val token = remember { Any() }
    DisposableEffect(controller, token) {
        onDispose { controller?.setComposerFocus(token, focused = false) }
    }
    Modifier.onFocusChanged { state -> controller?.setComposerFocus(token, focused = state.hasFocus) }
}

/** Which leading navigation affordance a detail header renders (1:1 parity with iOS iPad detail bar). */
enum class AdaptiveDetailLeadingKind { NONE, BACK, MAXIMIZE_CONTENT, SHOW_SIDEBAR }

/** Pure decision for detail header leading chrome: fullscreen/sidebar toggle at split root (scoped by entry key), else Back. */
fun resolveAdaptiveDetailLeading(
    showsSidebarToggleAtDetailRoot: Boolean,
    sidebarVisible: Boolean,
    allowSidebarToggle: Boolean,
    hasBack: Boolean,
): AdaptiveDetailLeadingKind = when {
    allowSidebarToggle && showsSidebarToggleAtDetailRoot ->
        if (sidebarVisible) AdaptiveDetailLeadingKind.MAXIMIZE_CONTENT else AdaptiveDetailLeadingKind.SHOW_SIDEBAR
    hasBack -> AdaptiveDetailLeadingKind.BACK
    else -> AdaptiveDetailLeadingKind.NONE
}

/** Resolves the leading kind synchronously from [LocalAdaptiveDetailState] + [LocalGoatEntryKey] (zero 1-frame flash). */
@Composable
fun rememberAdaptiveDetailLeadingKind(
    allowSidebarToggle: Boolean,
    hasBack: Boolean,
): AdaptiveDetailLeadingKind {
    val detailState = LocalAdaptiveDetailState.current
    val entryKey = LocalGoatEntryKey.current
    val isCurrentDetailRoot = detailState != null &&
        detailState.canToggleSidebar &&
        detailState.detailRootEntryKey != null &&
        detailState.detailRootEntryKey == entryKey
    return resolveAdaptiveDetailLeading(
        showsSidebarToggleAtDetailRoot = isCurrentDetailRoot,
        sidebarVisible = detailState?.sidebarVisible == true,
        allowSidebarToggle = allowSidebarToggle,
        hasBack = hasBack,
    )
}

/**
 * Single leading header control for detail routes: in split view at detail root (Thread, Bot Chat, Draft,
 * PR Detail), renders the discoverable Maximize / Show sidebar button instead of a redundant Back arrow;
 * on nested detail pages, overlay routes, workspace pages (Inbox/Library), or compact phones, renders Back.
 */
@Composable
fun AdaptiveDetailLeadingButton(
    onBack: (() -> Unit)?,
    allowSidebarToggle: Boolean = true,
    backIcon: ImageVector = Icons.AutoMirrored.Rounded.ArrowBack,
    backContentDescription: String = stringResource(R.string.action_back),
    modifier: Modifier = Modifier,
) {
    val controller = LocalAdaptiveWorkspace.current
    val kind = rememberAdaptiveDetailLeadingKind(
        allowSidebarToggle = allowSidebarToggle,
        hasBack = onBack != null,
    )
    when (kind) {
        AdaptiveDetailLeadingKind.NONE -> Unit
        AdaptiveDetailLeadingKind.MAXIMIZE_CONTENT -> GoatHeaderCircleButton(
            icon = Icons.Rounded.OpenInFull,
            contentDescription = stringResource(R.string.adaptive_sidebar_maximize),
            onClick = { controller?.toggleSidebar() },
            modifier = modifier,
        )
        AdaptiveDetailLeadingKind.SHOW_SIDEBAR -> GoatHeaderCircleButton(
            icon = Icons.AutoMirrored.Outlined.ViewSidebar,
            contentDescription = stringResource(R.string.adaptive_sidebar_show),
            onClick = { controller?.toggleSidebar() },
            modifier = modifier,
        )
        AdaptiveDetailLeadingKind.BACK -> GoatHeaderCircleButton(
            icon = backIcon,
            contentDescription = backContentDescription,
            onClick = checkNotNull(onBack),
            modifier = modifier,
        )
    }
}
