package si.goat.mobile.navigation

import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.staticCompositionLocalOf

/** The stack entry a screen is drawn for; null on the workspace (Home). */
val LocalGoatEntryKey = staticCompositionLocalOf<Long?> { null }

/**
 * RN `navigation.addListener("beforeRemove", ...)` for the entry this screen is drawn in: when a form sheet is
 * tapped or dragged away, [blocks] runs first, and returning true keeps the entry (the screen asks the person,
 * as RN's guard does with `event.preventDefault()`). System Back reaches the screen's own BackHandler first.
 */
@Composable
fun GoatBeforeRemove(blocks: () -> Boolean) {
    val key = LocalGoatEntryKey.current ?: return
    val navigator = LocalGoatNavigator.current
    val current by rememberUpdatedState(blocks)
    DisposableEffect(navigator, key) {
        navigator.beforeRemoveGuards[key] = { current() }
        onDispose { navigator.beforeRemoveGuards.remove(key) }
    }
}
