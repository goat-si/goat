package si.goat.mobile.designsystem.components

import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.focus.FocusRequester

/** [FocusRequester.requestFocus] throws while its field is not on screen. False then, and the app goes on without the focus. */
internal fun FocusRequester.requestFocusSafely(): Boolean = runCatching { requestFocus() }.isSuccess

/** For a field that opens with the focus. In a sheet or a list it can come one frame after the effect that asks for the focus. */
internal suspend fun FocusRequester.requestFocusWhenShown(): Boolean {
    if (requestFocusSafely()) return true
    withFrameNanos { }
    return requestFocusSafely()
}
