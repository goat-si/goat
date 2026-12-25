package si.goat.mobile.core.models

import java.util.Locale
import org.json.JSONObject

/**
 * The Codex app's own link to a conversation, `codex://threads/<uuid>` (#7315). An import makes the thread `codex-<uuid>` of it, so the
 * link names that thread. Its other addresses mean nothing here.
 */
internal object CodexThreadLink {
    const val PREFIX = "codex://threads/"
    private const val THREAD_PREFIX = "codex-"
    private val SESSION = Regex("[0-9a-fA-F]{8}(?:-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}")

    fun threadIdOf(href: String): String? =
        if (href.startsWith(PREFIX, ignoreCase = true)) session(href.substring(PREFIX.length))?.let { THREAD_PREFIX + it } else null

    /** The session behind the id of an imported thread. A thread GOAT itself started on that session has another id. */
    fun sessionOfThreadId(threadId: String): String? = if (threadId.startsWith(THREAD_PREFIX)) session(threadId.substring(THREAD_PREFIX.length)) else null

    /** The session a card's `engineRef` names, when Codex runs the thread. */
    fun sessionOfEngine(engineRef: JSONObject?): String? =
        if (engineRef?.opt("driver") == "codex") (engineRef.opt("id") as? String)?.let(::session) else null

    private fun session(text: String): String? = if (SESSION.matches(text)) text.lowercase(Locale.ROOT) else null
}
