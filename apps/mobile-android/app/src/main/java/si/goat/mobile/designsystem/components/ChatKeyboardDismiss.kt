package si.goat.mobile.designsystem.components

import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.PointerInputScope
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalSoftwareKeyboardController

/**
 * Closes the software keyboard when the person taps or drags the chat, as iOS ChatKeyboardDismissSupport does.
 *
 * It only watches. No event is consumed, so links, buttons and long presses under the finger keep working. The message
 * box keeps its focus, because clearing focus ends the input connection and drops a Korean syllable still being composed.
 */
@Composable
fun Modifier.dismissKeyboardOnChatTouch(): Modifier {
    val keyboard by rememberUpdatedState(LocalSoftwareKeyboardController.current)
    return pointerInput(Unit) { watchChatTouches { keyboard?.hide() } }
}

/** Calls [onTouch] once for each tap, and once when a drag passes the touch slop. A long press calls nothing. */
private suspend fun PointerInputScope.watchChatTouches(onTouch: () -> Unit) = awaitEachGesture {
    val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
    while (true) {
        val change = awaitPointerEvent(PointerEventPass.Initial).changes.firstOrNull { it.id == down.id } ?: break
        val dragged = (change.position - down.position).getDistance() > viewConfiguration.touchSlop
        val tapped = !change.pressed && change.uptimeMillis - down.uptimeMillis < viewConfiguration.longPressTimeoutMillis
        if (dragged || tapped) onTouch()
        if (dragged || !change.pressed) break
    }
}
