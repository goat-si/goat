package si.goat.mobile.features.liveview.remotebrowser

import android.view.KeyEvent
import androidx.annotation.StringRes
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.Backspace
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.ArrowForward
import androidx.compose.material.icons.automirrored.rounded.KeyboardReturn
import androidx.compose.material.icons.automirrored.rounded.KeyboardTab
import androidx.compose.material.icons.rounded.ArrowDownward
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.ui.graphics.vector.ImageVector
import si.goat.mobile.R

/** Keys that are not text, named as a web page sees them (KeyboardEvent key, code and keyCode). */
enum class RemoteBrowserKey(
    val key: String,
    val keyCode: Int,
    val androidKeyCode: Int,
    @StringRes val label: Int,
    internal val icon: ImageVector?,
) {
    ENTER("Enter", 13, KeyEvent.KEYCODE_ENTER, R.string.b25_a4_key_enter, Icons.AutoMirrored.Rounded.KeyboardReturn),
    BACKSPACE("Backspace", 8, KeyEvent.KEYCODE_DEL, R.string.b25_a4_key_backspace, Icons.AutoMirrored.Outlined.Backspace),
    TAB("Tab", 9, KeyEvent.KEYCODE_TAB, R.string.b25_a4_key_tab, Icons.AutoMirrored.Rounded.KeyboardTab),
    ESCAPE("Escape", 27, KeyEvent.KEYCODE_ESCAPE, R.string.b25_a4_key_escape, null),
    ARROW_LEFT("ArrowLeft", 37, KeyEvent.KEYCODE_DPAD_LEFT, R.string.b25_a4_key_left, Icons.AutoMirrored.Rounded.ArrowBack),
    ARROW_UP("ArrowUp", 38, KeyEvent.KEYCODE_DPAD_UP, R.string.b25_a4_key_up, Icons.Rounded.ArrowUpward),
    ARROW_DOWN("ArrowDown", 40, KeyEvent.KEYCODE_DPAD_DOWN, R.string.b25_a4_key_down, Icons.Rounded.ArrowDownward),
    ARROW_RIGHT("ArrowRight", 39, KeyEvent.KEYCODE_DPAD_RIGHT, R.string.b25_a4_key_right, Icons.AutoMirrored.Rounded.ArrowForward),
    ;

    companion object {
        /** The key a physical or on-screen keyboard sent, if the page should get it. */
        fun fromAndroid(keyCode: Int): RemoteBrowserKey? =
            if (keyCode == KeyEvent.KEYCODE_NUMPAD_ENTER) ENTER else entries.firstOrNull { it.androidKeyCode == keyCode }
    }
}
