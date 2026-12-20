package si.goat.mobile.features.adaptive

import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.DisposableEffect
import androidx.compose.ui.Modifier
import androidx.compose.ui.composed
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.unit.dp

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
 * Marks the thread composer's text field (RN setComposerEditing, AdaptiveWorkspaceLayout.tsx:244-251): while it has
 * focus, a split below 840dp hides the list for the soft keyboard. Focus anywhere else in the thread does not count.
 */
fun Modifier.adaptiveComposerInput(): Modifier = composed {
    val controller = LocalAdaptiveWorkspace.current
    DisposableEffect(controller) { onDispose { controller?.composerEditing = false } }
    Modifier.onFocusChanged { state -> controller?.composerEditing = state.hasFocus }
}
