package si.goat.mobile.navigation

import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.mutableStateMapOf

/**
 * The pages an AnimatedContent has composed, those that are still sliding out included. The back gesture shows the page below under
 * the finger, and a page may only be composed once: its saved state has one key, and Compose throws when that key is used twice.
 */
internal class PagesOnScreen {
    private val keys = mutableStateMapOf<Long, Unit>()

    operator fun contains(key: Long): Boolean = key in keys

    @Composable
    fun Track(key: Long) = DisposableEffect(key) {
        keys[key] = Unit
        onDispose { keys.remove(key) }
    }
}
