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
 * It only watches, after the content ([watchChatTouches]). No event is consumed, so links, buttons and long presses under
 * the finger keep working, and a touch that a control takes leaves the keyboard alone. The message box keeps its focus,
 * because clearing focus ends the input connection and drops a Korean syllable still being composed.
 */
@Composable
fun Modifier.dismissKeyboardOnChatTouch(): Modifier {
    val keyboard by rememberUpdatedState(LocalSoftwareKeyboardController.current)
    return pointerInput(Unit) { watchChatTouches(onTap = { keyboard?.hide() }, onDrag = { keyboard?.hide() }) }
}

/**
 * The touches of a chat that are meant for the chat itself. [onTap] runs for a tap that nothing under the finger took: a
 * button, a link, a chip or a text field consumes its tap, and then the tap is theirs (P0-22: a tap in an inline answer
 * must not take the focus from it in the middle of a Korean syllable). [onDrag] runs once when the finger passes the touch
 * slop before a long press, which is a scroll of the chat. A long press, and a drag that follows one, select words or
 * text and call nothing.
 *
 * It reads the Final pass, after the content has seen each event, and consumes nothing.
 */
internal suspend fun PointerInputScope.watchChatTouches(onTap: () -> Unit, onDrag: () -> Unit) = awaitEachGesture {
    val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Final)
    while (true) {
        val change = awaitPointerEvent(PointerEventPass.Final).changes.firstOrNull { it.id == down.id } ?: break
        if (change.uptimeMillis - down.uptimeMillis >= viewConfiguration.longPressTimeoutMillis) break
        if ((change.position - down.position).getDistance() > viewConfiguration.touchSlop) {
            onDrag()
            break
        }
        if (!change.pressed) {
            if (!change.isConsumed) onTap()
            break
        }
    }
}
