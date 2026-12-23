package si.goat.mobile.features.threads.detail

import android.content.Context
import android.content.SharedPreferences
import java.util.concurrent.ConcurrentHashMap
import org.json.JSONObject
import si.goat.mobile.core.models.NewTaskStartRequest
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.newtask.NewTaskSentStart

/** A "Work locally" start that left the phone and whose answer has not come. It is sent again word for word, or not at all. */
internal data class ThreadSentLocally(val requestId: String, val environmentId: String, val projectId: String, val projectRoot: String, val sent: NewTaskSentStart) {
    /** What the start is made of went out with [sent], which the client repeats as it is. */
    fun request() = NewTaskStartRequest(
        requestId = requestId, environmentId = environmentId, projectId = projectId, workspaceRoot = projectRoot, workspaceMode = NewTaskWorkspaceMode.LOCAL,
        branch = null, worktreePath = null, startFromOrigin = false, selection = ComposerSelection(), text = "", attachments = emptyList(),
    )
}

/**
 * Remembers those starts, and the threads whose messages went on elsewhere, also after Android ended the app. Without it a second tap
 * would run the same messages twice. An entry is on disk before its request leaves the phone.
 */
internal object ThreadWorkLocallyJournal {
    private const val FILE = "goat_work_locally"
    private const val MOVED = "moved"
    private val unanswered = ConcurrentHashMap<String, ThreadSentLocally>()
    private val moved: MutableSet<String> = ConcurrentHashMap.newKeySet()
    @Volatile private var saved: SharedPreferences? = null

    @Synchronized
    fun attach(context: Context) {
        val file = context.applicationContext.getSharedPreferences(FILE, Context.MODE_PRIVATE)
        if (saved === file) return
        saved = file
        for ((threadKey, value) in file.all) {
            if (value == MOVED) moved += threadKey else (value as? String)?.let(::read)?.let { unanswered.putIfAbsent(threadKey, it) }
        }
    }

    fun unanswered(threadKey: String): ThreadSentLocally? = unanswered[threadKey]
    fun isMoved(threadKey: String): Boolean = threadKey in moved

    /** False when it could not be saved. Then the request must not leave. */
    fun sending(threadKey: String, start: ThreadSentLocally): Boolean {
        val file = saved
        if (file != null && !file.edit().putString(threadKey, write(start)).commit()) return false
        unanswered[threadKey] = start
        return true
    }

    fun moved(threadKey: String) {
        moved += threadKey
        unanswered.remove(threadKey)
        saved?.edit()?.putString(threadKey, MOVED)?.commit()
    }

    fun refused(threadKey: String) {
        unanswered.remove(threadKey)
        saved?.edit()?.remove(threadKey)?.commit()
    }

    private fun write(start: ThreadSentLocally): String = JSONObject()
        .put("requestId", start.requestId).put("environmentId", start.environmentId).put("projectId", start.projectId)
        .put("projectRoot", start.projectRoot).put("sentAtMs", start.sent.atMs).put("params", start.sent.params).toString()

    private fun read(json: String): ThreadSentLocally? = runCatching {
        val from = JSONObject(json)
        ThreadSentLocally(
            from.getString("requestId"), from.getString("environmentId"), from.getString("projectId"), from.getString("projectRoot"),
            NewTaskSentStart(from.getLong("sentAtMs"), from.getString("params")),
        )
    }.getOrNull()

    /** As if Android had ended the app. With [andSaved] nothing is left on disk either. */
    internal fun forgetForTests(andSaved: Boolean) {
        if (andSaved) saved?.edit()?.clear()?.commit()
        saved = null
        moved.clear()
        unanswered.clear()
    }
}
