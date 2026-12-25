package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.focusable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.input.InputMode
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalInputModeManager
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.richcontent.selection.LocalMessageMenu

/**
 * The bubble of a reply. With [onOpenMenu] it has no "..." under it: a long press on its words has the actions in the toolbar of the
 * selection, a long press beside the words opens [menu] right away, and so does Enter or the Menu key when a keyboard moved to the bubble.
 */
@Composable
internal fun GoatBotBubbleSurface(
    onOpenMenu: (() -> Unit)?,
    menu: @Composable () -> Unit,
    shape: Shape,
    color: Color,
    borderColor: Color,
    modifier: Modifier = Modifier,
    content: @Composable () -> Unit,
) {
    var hasKeyFocus by remember { mutableStateOf(false) }
    Surface(
        modifier = if (onOpenMenu == null) modifier else modifier.opensWithKeys(onOpenMenu) { hasKeyFocus = it },
        shape = shape,
        color = color,
        border = if (hasKeyFocus) BorderStroke(2.dp, GoatTheme.colors.focus) else BorderStroke(GoatTokens.BorderWidth, borderColor),
        tonalElevation = 0.dp,
        shadowElevation = 0.dp,
    ) {
        CompositionLocalProvider(LocalMessageMenu provides onOpenMenu) {
            Box {
                if (onOpenMenu != null) {
                    // Behind the content, so whatever answers a touch there still does.
                    Box(Modifier.matchParentSize().pointerInput(onOpenMenu) { detectTapGestures(onLongPress = { onOpenMenu() }) })
                }
                content()
                if (onOpenMenu != null) menu()
            }
        }
    }
}

@Composable
private fun Modifier.opensWithKeys(onOpen: () -> Unit, onFocus: (Boolean) -> Unit): Modifier {
    val input = LocalInputModeManager.current
    return onFocusChanged { onFocus(it.isFocused) }
        .onKeyEvent { event ->
            val opens = event.key == Key.Enter || event.key == Key.Menu
            if (opens && event.type == KeyEventType.KeyUp) onOpen()
            opens
        }
        // A finger does not move the focus here, or it would leave the composer.
        .focusProperties { canFocus = input.inputMode == InputMode.Keyboard }
        .focusable()
}
