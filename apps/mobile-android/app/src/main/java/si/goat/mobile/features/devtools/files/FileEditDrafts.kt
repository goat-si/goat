package si.goat.mobile.features.devtools.files

import android.content.Context
import android.util.AtomicFile
import java.io.File
import java.security.MessageDigest
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.features.secrets.ComposerSecretScanner

/** Files that hold keys by their name. */
private val SECRET_FILE = Regex("""(?:^|/)(?:\.env(?:\..*)?|\.netrc|\.npmrc|\.pgpass|id_[a-z0-9]+|credentials|[^/]*\.(?:pem|key|p12|pfx|jks|keystore))$""", RegexOption.IGNORE_CASE)

internal fun isSecretFile(path: String): Boolean = SECRET_FILE.containsMatchIn(path)

/**
 * Unsaved text of edited files, newest last, with the version of the file it was written on. It is also in the app's own storage, which
 * no backup reads, so it is still there after Android ended the app.
 */
@OptIn(ExperimentalCoroutinesApi::class)
internal object FileEditDrafts {
    private const val MAX = 20
    private const val FOLDER = "file-edits"
    private const val MAX_AGE_MS = 30L * 24L * 60L * 60L * 1000L

    /** Letters typed quickly are one write. */
    private const val WRITE_DELAY_MS = 300L

    private val disk = CoroutineScope(SupervisorJob() + Dispatchers.IO.limitedParallelism(1))
    private val drafts = LinkedHashMap<String, FileEditState>()

    /** The computers a draft goes with: the one that has the file, and the one the calls go through. */
    private val machines = HashMap<String, Set<String>>()

    /** What the disk does not have yet. Null stands for a draft to delete. */
    private val waiting = HashMap<String, FileEditState?>()
    private var folder: File? = null

    @Synchronized
    fun attach(context: Context) {
        if (folder != null) return
        val opened = File(context.applicationContext.noBackupFilesDir, FOLDER)
        folder = opened
        disk.launch { trim(opened) }
    }

    fun of(key: String): FileEditState? = find(key)?.copy(isSaving = false, error = null, conflict = null, confirmsDiscard = false)

    @Synchronized
    private fun find(key: String): FileEditState? {
        drafts[key]?.let { return it }
        if (key in waiting) return waiting[key]
        val (saved, owners) = folder?.let { read(file(it, key), key) } ?: return null
        drafts[key] = saved
        machines[key] = owners
        return saved
    }

    @Synchronized
    fun put(key: String, editing: FileEditState?, owners: Set<String> = emptySet()) {
        drafts.remove(key)
        if (editing != null) {
            drafts[key] = editing
            machines[key] = owners
        }
        if (drafts.size > MAX) drafts.remove(drafts.keys.first())
        if (folder == null) return
        val isFirst = key !in waiting
        waiting[key] = editing
        if (isFirst || editing == null) disk.launch {
            if (editing != null) delay(WRITE_DELAY_MS)
            flush(key)
        }
    }

    /** Deletes the drafts of a computer that was removed from this phone. [nodeIds] are the environments by node id. */
    @Synchronized
    fun forgetMachine(environmentId: String, nodeIds: Map<String, String> = emptyMap()) {
        val opened = folder ?: return
        fun isOwner(id: String) = id == environmentId || nodeIds[id] == environmentId
        drafts.keys.filter { key -> machines[key].orEmpty().any(::isOwner) }.forEach { put(it, null) }
        disk.launch {
            opened.listFiles().orEmpty().forEach { saved ->
                val owners = runCatching { ownersIn(JSONObject(saved.readText())) }.getOrNull().orEmpty()
                if (owners.any(::isOwner)) saved.delete()
            }
        }
    }

    private fun ownersIn(saved: JSONObject): Set<String> =
        saved.getJSONArray("machines").let { list -> (0 until list.length()).mapTo(LinkedHashSet()) { list.getString(it) } }

    /** Keys stay in memory only, as in the rest of the app. */
    private fun holdsSecret(editing: FileEditState): Boolean = isSecretFile(editing.original.path) ||
        ComposerSecretScanner.detect(editing.draft).isNotEmpty() || ComposerSecretScanner.detect(editing.original.text).isNotEmpty()

    private fun flush(key: String) {
        val (target, editing, owners) = synchronized(this) {
            if (key !in waiting) return
            Triple(file(folder ?: return, key), waiting[key], machines[key].orEmpty())
        }
        runCatching { if (editing == null || holdsSecret(editing)) AtomicFile(target).delete() else write(target, key, editing, owners) }
            .onFailure { logFailure("kept", it) }
        synchronized(this) {
            // Something newer was typed meanwhile, and goes out next.
            if (waiting[key] === editing) {
                waiting.remove(key)
                if (key !in drafts) machines.remove(key)
            } else {
                disk.launch { flush(key) }
            }
        }
    }

    private fun file(folder: File, key: String): File =
        File(folder, MessageDigest.getInstance("SHA-256").digest(key.toByteArray()).joinToString("") { "%02x".format(it) } + ".json")

    private fun write(target: File, key: String, editing: FileEditState, owners: Set<String>) {
        target.parentFile?.mkdirs()
        val file = editing.original
        val saved = JSONObject().put("key", key).put("path", file.path).put("text", file.text).put("version", file.version)
            .put("encoding", file.encoding).put("bom", file.bom).put("lineEnding", file.lineEnding).put("draft", editing.draft)
            .put("machines", JSONArray(owners))
        val atomic = AtomicFile(target)
        val stream = atomic.startWrite()
        try {
            stream.write(saved.toString().toByteArray())
            atomic.finishWrite(stream)
        } catch (failure: Exception) {
            atomic.failWrite(stream)
            throw failure
        }
    }

    private fun read(target: File, key: String): Pair<FileEditState, Set<String>>? = runCatching {
        if (!target.exists()) return null
        val saved = JSONObject(String(AtomicFile(target).readFully()))
        if (saved.getString("key") != key) return null
        val original = WorkspaceFileRevision(
            path = saved.getString("path"), text = saved.getString("text"), version = saved.getString("version"),
            encoding = saved.getString("encoding"), bom = saved.getBoolean("bom"), lineEnding = saved.getString("lineEnding"),
        )
        FileEditState(original, saved.getString("draft")) to ownersIn(saved)
    }.onFailure { logFailure("read", it) }.getOrNull()

    /** Without the message: the one of a JSON error repeats the text. */
    private fun logFailure(what: String, error: Throwable) = GoatCoreLog.w("Unsaved file text could not be $what (${error::class.java.simpleName})")

    private fun trim(folder: File) {
        val saved = folder.listFiles().orEmpty().sortedByDescending(File::lastModified)
        val oldest = System.currentTimeMillis() - MAX_AGE_MS
        saved.filterIndexed { index, file -> index >= MAX || file.lastModified() < oldest }.forEach(File::delete)
    }

    /** As if Android had ended the app after everything was written. */
    internal fun restartForTests() {
        val end = System.nanoTime() + 5_000_000_000L
        while (synchronized(this) { waiting.isNotEmpty() } && System.nanoTime() < end) Thread.onSpinWait()
        runBlocking { disk.launch {}.join() } // One after the other: everything asked for before this is done now.
        synchronized(this) {
            drafts.clear()
            machines.clear()
            folder = null
        }
    }
}
