package si.goat.mobile.features.devtools.mcpapp

import kotlin.coroutines.resume
import kotlinx.coroutines.CancellableContinuation
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.suspendCancellableCoroutine
import si.goat.mobile.core.media.McpAppDocument

/** UI phase of the MCP app full-screen body (`McpAppFullscreenScreen.tsx` + `McpAppWebView.tsx`). */
sealed interface McpAppBodyPhase {
    data object Resolving : McpAppBodyPhase
    data object Unavailable : McpAppBodyPhase
    data class Active(
        val document: McpAppDocument,
        val generation: Int,
        val documentKey: Int,
        val loaded: Boolean,
    ) : McpAppBodyPhase

    data class NavigatedAway(val server: String?) : McpAppBodyPhase
    data class Closed(val server: String?) : McpAppBodyPhase
    data class Failed(val server: String?) : McpAppBodyPhase
}

/** Pure state transitions for the MCP app document lifecycle, crash restart once, and restore. */
object McpAppStateMachine {
    private fun normalizedServer(server: String?): String? =
        server?.trim()?.takeIf { it.isNotEmpty() }

    fun serverLabel(server: String?, defaultTitle: String): String =
        normalizedServer(server) ?: defaultTitle

    fun onResolved(document: McpAppDocument, documentKey: Int = 0): McpAppBodyPhase {
        if (!isAllowedMcpAppExternalUrl(document.frameUrl)) {
            return McpAppBodyPhase.Failed(normalizedServer(document.server))
        }
        return McpAppBodyPhase.Active(
            document = document,
            generation = 0,
            documentKey = documentKey,
            loaded = false,
        )
    }

    fun onResolveFailed(): McpAppBodyPhase = McpAppBodyPhase.Unavailable

    fun onSessionFailed(server: String?): McpAppBodyPhase =
        McpAppBodyPhase.Failed(normalizedServer(server))

    fun onPageLoaded(phase: McpAppBodyPhase): McpAppBodyPhase =
        if (phase is McpAppBodyPhase.Active) phase.copy(loaded = true) else phase

    /** Resets loaded state when an active inline WebView is evicted, scrolled offscreen, or backgrounded. */
    fun onDeactivated(phase: McpAppBodyPhase): McpAppBodyPhase =
        if (phase is McpAppBodyPhase.Active && phase.loaded) phase.copy(loaded = false) else phase

    /**
     * RN `restart` (`McpAppWebView.tsx:293-303`): restart once when the render process crashes
     * (`generation == 0 -> 1`), then transition to the crashed/unable-to-load state.
     */
    fun onRenderProcessGone(phase: McpAppBodyPhase): McpAppBodyPhase {
        if (phase !is McpAppBodyPhase.Active) return phase
        return if (phase.generation == 0) {
            phase.copy(generation = 1, loaded = false)
        } else {
            McpAppBodyPhase.Failed(normalizedServer(phase.document.server))
        }
    }

    fun onLoadError(phase: McpAppBodyPhase): McpAppBodyPhase =
        if (phase is McpAppBodyPhase.Active) {
            McpAppBodyPhase.Failed(normalizedServer(phase.document.server))
        } else {
            phase
        }

    fun onNavigatedAway(phase: McpAppBodyPhase): McpAppBodyPhase =
        if (phase is McpAppBodyPhase.Active) {
            McpAppBodyPhase.NavigatedAway(normalizedServer(phase.document.server))
        } else {
            phase
        }

    fun onClosed(phase: McpAppBodyPhase): McpAppBodyPhase =
        if (phase is McpAppBodyPhase.Active) {
            McpAppBodyPhase.Closed(normalizedServer(phase.document.server))
        } else {
            phase
        }

    fun onRestore(document: McpAppDocument, previousDocumentKey: Int): McpAppBodyPhase.Active =
        McpAppBodyPhase.Active(
            document = document,
            generation = 0,
            documentKey = previousDocumentKey + 1,
            loaded = false,
        )
}

/**
 * Awaits user confirmation via a Compose `AlertDialog` (`McpAppWebView.tsx:173-185`).
 * Mirrors Android's alert replacement behavior: a newer confirm request immediately declines any
 * earlier pending request with `false`, and [dismissAll] declines on teardown or screen exit.
 */
class McpAppConfirmController(
    private val cancelLabel: String,
) {
    private data class PendingEntry(
        val id: Long,
        val prompt: McpAppConfirmPrompt,
        val continuation: CancellableContinuation<Boolean>,
    )

    private val lock = Any()
    private var nextId = 0L
    private var active: PendingEntry? = null

    private val _pending = MutableStateFlow<McpAppConfirmPrompt?>(null)
    val pending: StateFlow<McpAppConfirmPrompt?> = _pending.asStateFlow()

    suspend fun confirm(title: String, message: String, action: String): Boolean =
        suspendCancellableCoroutine { continuation ->
            val prompt = McpAppConfirmPrompt(
                title = title,
                message = message,
                action = action,
                cancelLabel = cancelLabel,
            )
            val entryId: Long
            val replaced: PendingEntry?
            synchronized(lock) {
                nextId += 1L
                entryId = nextId
                replaced = active
                active = PendingEntry(entryId, prompt, continuation)
                _pending.value = prompt
            }
            if (replaced != null && replaced.continuation.isActive) {
                replaced.continuation.resume(false)
            }
            continuation.invokeOnCancellation {
                synchronized(lock) {
                    if (active?.id == entryId) {
                        active = null
                        _pending.value = null
                    }
                }
            }
        }

    fun respond(approved: Boolean) {
        val current = synchronized(lock) {
            val existing = active
            active = null
            _pending.value = null
            existing
        }
        if (current != null && current.continuation.isActive) {
            current.continuation.resume(approved)
        }
    }

    fun dismissAll() {
        respond(approved = false)
    }
}

/**
 * Bounded in-memory LRU cache of measured inline MCP app heights (`widgetWebViewLru.ts:15,82`).
 * Preserves the last app-reported height when an inline feed row scrolls offscreen and returns.
 */
internal object McpAppInlineHeightCache {
    private const val MAX_ENTRIES = 512
    private val lock = Any()
    private val entries = object : LinkedHashMap<String, Int>(64, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, Int>?): Boolean =
            size > MAX_ENTRIES
    }

    fun slotKey(
        environmentId: String,
        threadId: String,
        itemId: String,
    ): String = "mcp-app:$environmentId:$threadId:$itemId"

    fun get(key: String): Int? = synchronized(lock) { entries[key] }

    fun put(key: String, heightDp: Int) {
        synchronized(lock) { entries[key] = heightDp }
    }

    fun clear() {
        synchronized(lock) { entries.clear() }
    }
}
