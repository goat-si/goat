package si.goat.mobile.features.richcontent.media

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import si.goat.mobile.features.richcontent.RichContentScope

/**
 * Loads an image again when its computer has a new connection and the image is not here yet: the download failed, or it still waits
 * for an answer that cannot come any more. [count] belongs to the keys of the effect that loads it.
 *
 * A download that a lost connection ended costs nothing. One that failed while the connection stayed does, and after
 * [MAX_FAILED_LOADS] of those the image is broken and only the person asks for it again.
 */
internal class ConnectionReloads {
    var count by mutableIntStateOf(0)
        private set
    private var connection: Long? = null
    private var failures = 0

    fun onConnection(next: Long, isLoaded: Boolean) {
        val before = connection
        connection = next
        if (before != null && next > 0L && next != before && !isLoaded && failures < MAX_FAILED_LOADS) count += 1
    }

    /** Runs one [load] and remembers whether it failed over a connection that was there all the time. */
    suspend fun track(load: suspend () -> DecodedMedia): DecodedMedia {
        val before = connection
        val loaded = load()
        val hasStayed = connection.let { it != null && it > 0L && it == (before ?: it) }
        if (loaded is DecodedMedia.Failed && hasStayed) failures += 1
        return loaded
    }

    internal companion object {
        const val MAX_FAILED_LOADS = 5
    }
}

@Composable
internal fun rememberConnectionReloads(scope: RichContentScope?, key: Any?, isLoaded: Boolean): ConnectionReloads {
    val reloads = remember(key) { ConnectionReloads() }
    val isHere by rememberUpdatedState(isLoaded)
    LaunchedEffect(scope?.host, scope?.environmentId, reloads) {
        scope?.host?.observeConnection(scope.environmentId)?.collect { reloads.onConnection(it, isHere) }
    }
    return reloads
}
