package si.goat.mobile.core.rpc

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONObject

/**
 * Validated live next-prompt suggestion from `HostFrame::PromptSuggestion`
 * (`crates/goat2-contracts/src/prompt_suggestion.rs:15-37`).
 */
data class ComposerPromptSuggestion(
    val text: String,
    val sourceRunId: String,
    val generatedAt: String,
)

/**
 * Live-only store for `HostFrame::PromptSuggestion` mirroring RN
 * `packages/client-runtime/src/goat2/promptSuggestions.ts:1-59`:
 * - Stores latest suggestion per `(environmentId, rawThreadId)`.
 * - Enforces contract bounds: non-blank, single line (no `\n`/`\r`), `<= 160` UTF-16 code units.
 * - Dismissal is keyed by `sourceRunId`, so resubscribe replays of the same run stay hidden
 *   while the next run's suggestion shows again.
 * - Cleared on `null` suggestion frame, `thread_reset`, or `clearEnvironment`.
 */
object PromptSuggestionFrameStore {
    const val MAX_UTF16_CODE_UNITS: Int = 160

    private val lock = Any()
    private val suggestions = HashMap<String, ComposerPromptSuggestion>()
    private val dismissedRunIds = HashMap<String, String>()
    private val _version = MutableStateFlow(0L)
    val version: StateFlow<Long> = _version.asStateFlow()

    fun textFits(text: String): Boolean =
        text.trim().isNotEmpty() &&
            !text.contains('\n') &&
            !text.contains('\r') &&
            text.length <= MAX_UTF16_CODE_UNITS

    fun parseSuggestion(obj: JSONObject?): ComposerPromptSuggestion? {
        if (obj == null) return null
        val text = if (obj.isNull("text")) "" else obj.optString("text", "")
        val sourceRunId = if (obj.isNull("sourceRunId")) "" else obj.optString("sourceRunId", "").trim()
        val generatedAt = if (obj.isNull("generatedAt")) "" else obj.optString("generatedAt", "").trim()
        if (!textFits(text) || sourceRunId.isEmpty()) return null
        return ComposerPromptSuggestion(
            text = text,
            sourceRunId = sourceRunId,
            generatedAt = generatedAt,
        )
    }

    fun handlePromptSuggestionFrame(environmentId: String, root: JSONObject) {
        val rawThreadId = if (root.isNull("threadId")) "" else root.optString("threadId", "").trim()
        if (rawThreadId.isEmpty()) return
        if (!root.has("suggestion") || root.isNull("suggestion")) {
            set(environmentId, rawThreadId, null)
            return
        }
        val parsed = parseSuggestion(root.optJSONObject("suggestion")) ?: return
        set(environmentId, rawThreadId, parsed)
    }

    fun set(environmentId: String, rawThreadId: String, suggestion: ComposerPromptSuggestion?) {
        val key = keyOf(environmentId, rawThreadId)
        val changed = synchronized(lock) {
            val previous = suggestions[key]
            if (previous == suggestion) {
                false
            } else {
                if (suggestion == null) {
                    suggestions.remove(key)
                } else {
                    suggestions[key] = suggestion
                }
                true
            }
        }
        if (changed) _version.update { it + 1L }
    }

    /** Returns the active suggestion for `(environmentId, rawThreadId)`, or null if absent or dismissed for its run. */
    fun get(environmentId: String, rawThreadId: String): ComposerPromptSuggestion? {
        val key = keyOf(environmentId, rawThreadId)
        return synchronized(lock) {
            val suggestion = suggestions[key] ?: return@synchronized null
            if (dismissedRunIds[key] == suggestion.sourceRunId) null else suggestion
        }
    }

    /** Dismisses the current suggestion for its `sourceRunId` (x button, typing, or tapping to fill). */
    fun dismiss(environmentId: String, rawThreadId: String) {
        val key = keyOf(environmentId, rawThreadId)
        val changed = synchronized(lock) {
            val current = suggestions[key] ?: return@synchronized false
            if (dismissedRunIds[key] == current.sourceRunId) {
                false
            } else {
                dismissedRunIds[key] = current.sourceRunId
                true
            }
        }
        if (changed) _version.update { it + 1L }
    }

    fun clearThread(environmentId: String, rawThreadId: String) {
        val cleanThread = rawThreadId.trim()
        if (cleanThread.isEmpty()) return
        set(environmentId, cleanThread, null)
    }

    fun clearEnvironment(environmentId: String) {
        val prefix = "${environmentId.trim()}\u0000"
        val changed = synchronized(lock) {
            val removedSuggestions = suggestions.keys.removeAll { it.startsWith(prefix) }
            val removedDismissals = dismissedRunIds.keys.removeAll { it.startsWith(prefix) }
            removedSuggestions || removedDismissals
        }
        if (changed) _version.update { it + 1L }
    }

    fun clearForTests() {
        synchronized(lock) {
            suggestions.clear()
            dismissedRunIds.clear()
        }
        _version.update { it + 1L }
    }

    private fun keyOf(environmentId: String, rawThreadId: String): String =
        "${environmentId.trim()}\u0000${rawThreadId.trim()}"
}
