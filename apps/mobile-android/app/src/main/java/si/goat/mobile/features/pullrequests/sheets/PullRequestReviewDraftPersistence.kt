package si.goat.mobile.features.pullrequests.sheets

import android.content.Context
import java.io.File
import java.io.FileOutputStream
import java.util.UUID
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.pullrequests.data.PendingReviewComment
import si.goat.mobile.features.pullrequests.data.PullRequestDiffSide
import si.goat.mobile.features.pullrequests.data.PullRequestReviewDraftStore
import si.goat.mobile.features.pullrequests.data.PullRequestReviewPosition
import si.goat.mobile.features.pullrequests.data.ReviewDraft
import si.goat.mobile.features.pullrequests.data.ReviewDraftPersistence

/**
 * File-backed [ReviewDraftPersistence] mirroring RN `usePullRequestReviewDraft.ts:28-74` and
 * `pullRequestReviewDrafts.ts:36-54`: stores a versioned JSON document at
 * `<filesDir>/pull-request-drafts/drafts.json` and writes atomically via a same-directory temp file,
 * fsync, and rename.
 */
class FileReviewDraftPersistence(private val file: File) : ReviewDraftPersistence {
    private val lock = Any()

    override fun load(): Map<String, ReviewDraft>? = synchronized(lock) {
        if (!file.exists()) return emptyMap()
        return try {
            val raw = file.readText(Charsets.UTF_8)
            decodeDocument(raw)
        } catch (_: Throwable) {
            null
        }
    }

    override fun save(drafts: Map<String, ReviewDraft>): Boolean = synchronized(lock) {
        val parent = file.parentFile ?: return false
        var temp: File? = null
        return try {
            if (!parent.exists() && !parent.mkdirs()) return false
            if (!parent.isDirectory) return false
            val payload = encodeDocument(drafts.filterValues { !it.isEmpty }).toByteArray(Charsets.UTF_8)
            temp = File(parent, ".drafts.${UUID.randomUUID()}.tmp")
            FileOutputStream(temp).use { out ->
                out.write(payload)
                out.flush()
                out.fd.sync()
            }
            if (temp.renameTo(file)) {
                true
            } else {
                temp.delete()
                false
            }
        } catch (_: Throwable) {
            temp?.delete()
            false
        }
    }

    companion object {
        const val FILE_RELATIVE_PATH = "pull-request-drafts/drafts.json"
        const val SCHEMA_VERSION = 1

        fun forContext(context: Context): FileReviewDraftPersistence =
            FileReviewDraftPersistence(File(context.filesDir, FILE_RELATIVE_PATH))

        internal fun encodeDocument(drafts: Map<String, ReviewDraft>): String {
            val root = JSONObject()
            root.put("version", SCHEMA_VERSION)
            val draftsObj = JSONObject()
            drafts.forEach { (key, draft) ->
                val entry = JSONObject()
                entry.put("summary", draft.summary)
                entry.put("comment", draft.comment)
                val comments = JSONArray()
                draft.comments.forEach { comment ->
                    comments.put(encodeComment(comment))
                }
                entry.put("comments", comments)
                draftsObj.put(key, entry)
            }
            root.put("drafts", draftsObj)
            return root.toString()
        }

        internal fun decodeDocument(raw: String): Map<String, ReviewDraft>? {
            val root = JSONObject(raw)
            val version = root.opt("version")
            if (version !is Int || version != SCHEMA_VERSION) return null
            val draftsObj = root.opt("drafts") as? JSONObject ?: return null
            val result = LinkedHashMap<String, ReviewDraft>(draftsObj.length())
            val keys = draftsObj.keys()
            while (keys.hasNext()) {
                val key = keys.next()
                val entry = draftsObj.opt(key) as? JSONObject ?: return null
                val summary = entry.opt("summary") as? String ?: return null
                val comment = entry.opt("comment") as? String ?: return null
                val commentsArr = entry.opt("comments") as? JSONArray ?: return null
                val comments = ArrayList<PendingReviewComment>(commentsArr.length())
                for (i in 0 until commentsArr.length()) {
                    val item = commentsArr.opt(i) as? JSONObject ?: return null
                    comments += decodeComment(item) ?: return null
                }
                result[key] = ReviewDraft(summary = summary, comment = comment, comments = comments)
            }
            return result
        }

        private fun encodeComment(comment: PendingReviewComment): JSONObject = JSONObject().apply {
            put("id", comment.id)
            put("path", comment.path)
            comment.oldPath?.let { put("oldPath", it) }
            put("position", encodePosition(comment.position))
            comment.startPosition?.let { put("startPosition", encodePosition(it)) }
            put("headSha", comment.headSha)
            put("code", comment.code)
            put("body", comment.body)
        }

        private fun decodeComment(obj: JSONObject): PendingReviewComment? {
            val id = obj.opt("id") as? String ?: return null
            val path = obj.opt("path") as? String ?: return null
            val oldPath = when (val v = obj.opt("oldPath")) {
                null, JSONObject.NULL -> null
                is String -> v
                else -> return null
            }
            val positionObj = obj.opt("position") as? JSONObject ?: return null
            val position = decodePosition(positionObj) ?: return null
            val startPosition = when (val v = obj.opt("startPosition")) {
                null, JSONObject.NULL -> null
                is JSONObject -> decodePosition(v) ?: return null
                else -> return null
            }
            val headSha = obj.opt("headSha") as? String ?: return null
            val code = obj.opt("code") as? String ?: return null
            val body = obj.opt("body") as? String ?: return null
            return PendingReviewComment(
                id = id,
                path = path,
                position = position,
                body = body,
                headSha = headSha,
                code = code,
                oldPath = oldPath,
                startPosition = startPosition,
            )
        }

        private fun encodePosition(position: PullRequestReviewPosition): JSONObject = JSONObject().apply {
            when (position) {
                is PullRequestReviewPosition.Added -> {
                    put("kind", "added")
                    put("newLine", position.newLine)
                }
                is PullRequestReviewPosition.Deleted -> {
                    put("kind", "deleted")
                    put("oldLine", position.oldLine)
                }
                is PullRequestReviewPosition.Context -> {
                    put("kind", "context")
                    put("oldLine", position.oldLine)
                    put("newLine", position.newLine)
                    put("side", position.side.wire)
                }
            }
        }

        private fun decodePosition(obj: JSONObject): PullRequestReviewPosition? = when (obj.opt("kind") as? String) {
            "added" -> (obj.opt("newLine") as? Int)?.let { PullRequestReviewPosition.Added(it) }
            "deleted" -> (obj.opt("oldLine") as? Int)?.let { PullRequestReviewPosition.Deleted(it) }
            "context" -> {
                val oldLine = obj.opt("oldLine") as? Int ?: return null
                val newLine = obj.opt("newLine") as? Int ?: return null
                val sideWire = obj.opt("side") as? String ?: return null
                val side = PullRequestDiffSide.entries.firstOrNull { it.wire == sideWire } ?: return null
                PullRequestReviewPosition.Context(oldLine = oldLine, newLine = newLine, side = side)
            }
            else -> null
        }
    }
}

/**
 * Process-wide holder for [PullRequestReviewDraftStore] backed by [FileReviewDraftPersistence].
 * Mirrors the module-scoped Atom in `usePullRequestReviewDraft.ts:18-50` so review drafts load once
 * per process and survive app restarts.
 */
object PullRequestReviewDraftHolder {
    private val lock = Any()

    @Volatile
    private var instance: PullRequestReviewDraftStore? = null

    fun get(context: Context): PullRequestReviewDraftStore {
        instance?.let { return it }
        return synchronized(lock) {
            instance?.let { return it }
            val appContext = context.applicationContext ?: context
            PullRequestReviewDraftStore(FileReviewDraftPersistence.forContext(appContext)).also { store ->
                store.load()
                instance = store
            }
        }
    }

    internal fun resetForTest() {
        synchronized(lock) {
            instance = null
        }
    }
}

/** The process-wide review draft store, read once from this device's files dir. */
@androidx.compose.runtime.Composable
internal fun rememberPullRequestReviewDrafts(): PullRequestReviewDraftStore {
    val context = androidx.compose.ui.platform.LocalContext.current
    return androidx.compose.runtime.remember(context) { PullRequestReviewDraftHolder.get(context) }
}

/** Draft saves outlive the screen that started them, as RN's module-level save queue does (usePullRequestReviewDraft.ts). */
object PullRequestDraftSaves {
    val scope: kotlinx.coroutines.CoroutineScope =
        kotlinx.coroutines.CoroutineScope(kotlinx.coroutines.SupervisorJob() + kotlinx.coroutines.Dispatchers.IO)
}
