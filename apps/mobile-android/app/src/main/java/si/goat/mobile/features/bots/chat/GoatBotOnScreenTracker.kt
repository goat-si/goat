package si.goat.mobile.features.bots.chat

import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.push.ClientPresenceClient

/**
 * Active GOAT Bot conversation currently visible to the user, matching RN
 * `apps/mobile/src/features/agent-awareness/botChatOnScreen.ts` and `GoatBotScreen.tsx:446`.
 */
data class GoatBotOnScreenRoute(
    val environmentId: String,
    val threadId: String,
) {
    val route: String
        get() = "/threads/$environmentId/$threadId"
}

/**
 * Process-scoped tracker of the foreground, uncovered GOAT Bot conversation on screen.
 * Used by foreground notification delivery and unread badge projection so alerts never fire
 * for the bot conversation the person is actively reading.
 */
object GoatBotOnScreenTracker {
    private val lock = Any()
    private val _current = MutableStateFlow<GoatBotOnScreenRoute?>(null)
    val current: StateFlow<GoatBotOnScreenRoute?> = _current.asStateFlow()

    fun currentRoute(): String? = _current.value?.route

    fun isOnScreen(environmentId: String?, threadId: String?): Boolean {
        val active = _current.value ?: return false
        val env = environmentId?.trim()?.takeIf { it.isNotEmpty() } ?: return false
        val rawTid = normalizeThreadId(env, threadId) ?: return false
        return active.environmentId == env && active.threadId == rawTid
    }

    /** Suppresses foreground push alerts for the bot conversation currently visible on screen. */
    fun shouldSuppressForegroundNotification(environmentId: String?, threadId: String?): Boolean =
        isOnScreen(environmentId, threadId)

    /** Suppresses unread badges/dots for the bot conversation currently visible on screen. */
    fun shouldSuppressUnreadBadge(environmentId: String?, threadId: String?): Boolean =
        isOnScreen(environmentId, threadId)

    /** The thread in front: a coding thread route, else the visible bot conversation. */
    fun threadOnScreenWith(routeThread: String?): String? = routeThread ?: currentRoute()

    /**
     * Marks a bot conversation as in front; the returned release clears it unless another
     * conversation replaced it in the meantime.
     */
    fun markOnScreen(environmentId: String, threadId: String): () -> Unit {
        val env = environmentId.trim()
        val rawTid = normalizeThreadId(env, threadId) ?: return {}
        if (env.isEmpty()) return {}
        val target = GoatBotOnScreenRoute(environmentId = env, threadId = rawTid)
        synchronized(lock) {
            _current.value = target
        }
        return {
            synchronized(lock) {
                if (_current.value == target) {
                    _current.value = null
                }
            }
        }
    }

    fun resetForTests() {
        synchronized(lock) {
            _current.value = null
        }
    }

    private fun normalizeThreadId(environmentId: String, rawThreadId: String?): String? {
        val trimmed = rawThreadId?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        return HostScopedThreadId.parse(trimmed, environmentId).threadId.takeIf { it.isNotBlank() }
    }
}

/** Observes whether the current [LocalLifecycleOwner] is at least [Lifecycle.State.RESUMED]. */
@Composable
internal fun rememberGoatBotLifecycleResumed(): Boolean {
    val lifecycleOwner = LocalLifecycleOwner.current
    var resumed by remember(lifecycleOwner) {
        mutableStateOf(lifecycleOwner.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED))
    }
    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            resumed = when (event) {
                Lifecycle.Event.ON_RESUME -> true
                Lifecycle.Event.ON_PAUSE, Lifecycle.Event.ON_STOP, Lifecycle.Event.ON_DESTROY -> false
                else -> lifecycleOwner.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }
    return resumed
}

/**
 * Keeps the active bot conversation registered in [GoatBotOnScreenTracker] and host
 * [ClientPresenceClient] strictly while the screen is composed, foregrounded (`RESUMED`), and
 * uncovered (not behind Home sheet or modal overlays).
 */
@Composable
internal fun GoatBotOnScreenEffect(
    visible: Boolean,
    environmentId: String?,
    threadId: String?,
    presenceClient: ClientPresenceClient? = null,
    resumed: Boolean = rememberGoatBotLifecycleResumed(),
) {
    DisposableEffect(visible, resumed, environmentId, threadId, presenceClient) {
        if (!visible || !resumed || environmentId.isNullOrBlank() || threadId.isNullOrBlank()) {
            onDispose {}
        } else {
            val env = environmentId.trim()
            val rawTid = HostScopedThreadId.parse(threadId.trim(), env).threadId
            val screen = Any()
            val release = GoatBotOnScreenTracker.markOnScreen(env, rawTid)
            presenceClient?.enterThread(env, rawTid, screen)
            onDispose {
                release()
                presenceClient?.leaveThread(env, rawTid, screen)
            }
        }
    }
}
