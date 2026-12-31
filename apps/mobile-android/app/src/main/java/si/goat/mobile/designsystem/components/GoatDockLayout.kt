package si.goat.mobile.designsystem.components

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.exclude
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.onConsumedWindowInsetsChanged
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.SubcomposeLayout
import androidx.compose.ui.platform.LocalDensity
import si.goat.mobile.designsystem.theme.GoatLayout

/**
 * The keyboard covers the bottom of the window. Its height decides: a floating keyboard is visible and covers nothing, isImeVisible
 * reads true until the window first receives insets, and the remaining IME inset is 0 under an ancestor that applied imePadding().
 * The dock and everything that leaves room for it ask here, so they never disagree.
 */
@Composable
fun isKeyboardOverWindow(): Boolean {
    val ime = WindowInsets.ime
    val density = LocalDensity.current
    // The height changes with every frame while the keyboard moves. Only the answer may redraw the caller.
    val isOver by remember(ime, density) { derivedStateOf { ime.getBottom(density) > 0 } }
    return isOver
}

/**
 * Lays [content] full height and floats [dock] over its bottom edge, so lists scroll beneath the
 * dock; [content] receives the bottom padding the dock covers. The dock is removed while the
 * keyboard is up unless that is for a field of the dock ([overKeyboard]), and [showDock] hides it on screens that have none.
 *
 * Mirrors the iOS phone shell (`WorkspaceShellView.swift:153-179`): the dock sits in a bottom
 * safe-area inset with 14pt side and 6pt vertical padding, without a backing, and is not shown while
 * the keyboard is visible (RN `WorkspaceMuseDock.tsx:143`). Replaces a `Scaffold` bottom bar and
 * FAB.
 *
 * Insets (edge to edge): the dock pads itself past the navigation bar with `windowInsetsPadding`,
 * which already leaves out what an ancestor consumed. Whether the keyboard is up reads its raw
 * height, so an ancestor's `imePadding()` does not leave the dock showing over the keyboard. With no
 * dock, [contentPadding] is the navigation bar or keyboard left after ancestor consumption, and it is
 * marked consumed so a nested `imePadding()` or `navigationBarsPadding()` does not add it twice.
 */
@Composable
fun GoatFloatingDockLayout(
    dock: @Composable () -> Unit,
    modifier: Modifier = Modifier,
    showDock: Boolean = true,
    overKeyboard: Boolean = false,
    content: @Composable (contentPadding: PaddingValues) -> Unit,
) {
    var consumed by remember { mutableStateOf(WindowInsets(0, 0, 0, 0)) }
    val navigationBars = WindowInsets.navigationBars
    val ime = WindowInsets.ime
    val dockVisible = showDock && (overKeyboard || !isKeyboardOverWindow())
    SubcomposeLayout(modifier = modifier.onConsumedWindowInsetsChanged { consumed = it }) { constraints ->
        val loose = constraints.copy(minWidth = 0, minHeight = 0)
        val dockPlaceables = if (dockVisible) {
            subcompose(DockSlot) {
                Box(
                    modifier = Modifier
                        // Raw insets: windowInsetsPadding subtracts ancestor consumption itself.
                        .windowInsetsPadding((if (overKeyboard) navigationBars.union(ime) else navigationBars).only(WindowInsetsSides.Horizontal + WindowInsetsSides.Bottom))
                        .padding(horizontal = GoatLayout.DockHorizontalInset, vertical = GoatLayout.DockVerticalInset),
                ) { dock() }
            }.map { it.measure(loose) }
        } else {
            emptyList()
        }
        val dockHeight = dockPlaceables.maxOfOrNull { it.height } ?: 0
        val remaining = navigationBars.union(ime).exclude(consumed)
        val bottomPadding = if (dockVisible) dockHeight else remaining.getBottom(this)
        val contentPadding = PaddingValues(bottom = bottomPadding.toDp())
        val contentPlaceables = subcompose(ContentSlot) {
            Box(modifier = Modifier.consumeWindowInsets(contentPadding)) { content(contentPadding) }
        }.map { it.measure(constraints) }
        val width = constraints.maxWidth
        val height = constraints.maxHeight
        layout(width, height) {
            contentPlaceables.forEach { it.place(0, 0) }
            dockPlaceables.forEach { it.place((width - it.width) / 2, height - it.height) }
        }
    }
}

private object DockSlot
private object ContentSlot
