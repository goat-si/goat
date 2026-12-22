package si.goat.mobile.features.adaptive

import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.DisposableEffect
import androidx.compose.ui.Modifier
import androidx.compose.ui.composed
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.unit.dp
import kotlin.math.max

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
 * Marks the thread composer's text field (RN setComposerEditing, AdaptiveWorkspaceLayout.tsx:244-251): while it has
 * focus, a split below 840dp hides the list for the soft keyboard. Focus anywhere else in the thread does not count.
 */
fun Modifier.adaptiveComposerInput(): Modifier = composed {
    val controller = LocalAdaptiveWorkspace.current
    DisposableEffect(controller) { onDispose { controller?.composerEditing = false } }
    Modifier.onFocusChanged { state -> controller?.composerEditing = state.hasFocus }
}
