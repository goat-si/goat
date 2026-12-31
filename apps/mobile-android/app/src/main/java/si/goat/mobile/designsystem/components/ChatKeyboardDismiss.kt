package si.goat.mobile.designsystem.components

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.onFocusedBoundsChanged
import androidx.compose.runtime.remember
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.composed
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.WindowInsets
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

/** The header and the empty space of a chat: a tap that nothing took hides the keyboard, and the message box keeps its focus. */
@Composable
fun Modifier.hideKeyboardOnTap(): Modifier {
    val keyboard by rememberUpdatedState(LocalSoftwareKeyboardController.current)
    return pointerInput(Unit) { watchChatTouches(onTap = { keyboard?.hide() }, onDrag = {}) }
}

/** When the last finger landed in a part of the screen that [ownsKeyboard]. */
private var ownedTouchAt = -1L

/** A chat, a composer or a terminal that decides itself when its keyboard closes. A tap in it is no tap outside a field. */
fun Modifier.ownsKeyboard(): Modifier = pointerInput(Unit) {
    awaitEachGesture { ownedTouchAt = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial).uptimeMillis }
}

/**
 * Ends the focus of a field on a tap outside it, and when a finger drags down into the keyboard, as iOS does (MOB-CRAFT-03). The app root
 * and every sheet that has a field carry it, because a sheet is a window of its own. It reads the Final pass and consumes nothing, so a
 * button or a row outside the field acts as well. By then a tap on another field has moved the focus there, and that field keeps it.
 */
@OptIn(ExperimentalFoundationApi::class)
fun Modifier.clearFocusOnOutsideTouch(): Modifier = composed {
    // Read here, where the modifier is attached, so a sheet clears the focus of its own window.
    val focusManager by rememberUpdatedState(LocalFocusManager.current)
    val keyboard = WindowInsets.ime
    val places = remember { arrayOfNulls<LayoutCoordinates>(2) }
    fun isInField(at: Offset): Boolean {
        val (screen, field) = places
        return screen?.isAttached == true && field?.isAttached == true && at in screen.localBoundingBoxOf(field)
    }
    onGloballyPositioned { places[0] = it }.onFocusedBoundsChanged { places[1] = it }.pointerInput(keyboard) {
        awaitEachGesture {
            val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Final)
            if (ownedTouchAt == down.uptimeMillis) return@awaitEachGesture
            var moved = false
            while (true) {
                val change = awaitPointerEvent(PointerEventPass.Final).changes.firstOrNull { it.id == down.id } ?: break
                moved = moved || (change.position - down.position).getDistance() > viewConfiguration.touchSlop
                val keyboardTop = size.height - keyboard.getBottom(this)
                if (moved && down.position.y < keyboardTop && change.position.y >= keyboardTop && keyboardTop < size.height) {
                    focusManager.clearFocus()
                    break
                }
                if (!change.pressed) {
                    val isTap = !moved && change.uptimeMillis - down.uptimeMillis < viewConfiguration.longPressTimeoutMillis
                    if (isTap && !isInField(change.position)) focusManager.clearFocus()
                    break
                }
            }
        }
    }
}
