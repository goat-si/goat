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
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreLog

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
        return folder?.let { read(file(it, key), key) }?.also { drafts[key] = it }
    }

    @Synchronized
    fun put(key: String, editing: FileEditState?) {
        drafts.remove(key)
        if (editing != null) drafts[key] = editing
        if (drafts.size > MAX) drafts.remove(drafts.keys.first())
        if (folder == null) return
        val isFirst = key !in waiting
        waiting[key] = editing
        if (isFirst || editing == null) disk.launch {
            if (editing != null) delay(WRITE_DELAY_MS)
            flush(key)
        }
    }

    /** Deletes the drafts of a computer that was removed from this phone. */
    @Synchronized
    fun forgetMachine(environmentId: String) {
        val opened = folder ?: return
        drafts.keys.filter { isOf(it, environmentId) }.forEach { put(it, null) }
        disk.launch {
            opened.listFiles().orEmpty().forEach { saved ->
                val key = runCatching { JSONObject(saved.readText()).getString("key") }.getOrNull()
                if (key != null && isOf(key, environmentId)) saved.delete()
            }
        }
    }

    /** A key begins with the computer the calls go to and the one that has the file. */
    private fun isOf(key: String, environmentId: String): Boolean =
        key.split('\u0000').let { it[0] == environmentId || environmentId in it.getOrElse(1) { "" } }

    private fun flush(key: String) {
        val (target, editing) = synchronized(this) {
            if (key !in waiting) return
            file(folder ?: return, key) to waiting[key]
        }
        runCatching { if (editing == null) AtomicFile(target).delete() else write(target, key, editing) }
            .onFailure { GoatCoreLog.w("Unsaved file text could not be kept", it) }
        synchronized(this) {
            // Something newer was typed meanwhile, and goes out next.
            if (waiting[key] === editing) waiting.remove(key) else disk.launch { flush(key) }
        }
    }

    private fun file(folder: File, key: String): File =
        File(folder, MessageDigest.getInstance("SHA-256").digest(key.toByteArray()).joinToString("") { "%02x".format(it) } + ".json")

    private fun write(target: File, key: String, editing: FileEditState) {
        target.parentFile?.mkdirs()
        val file = editing.original
        val saved = JSONObject().put("key", key).put("path", file.path).put("text", file.text).put("version", file.version)
            .put("encoding", file.encoding).put("bom", file.bom).put("lineEnding", file.lineEnding).put("draft", editing.draft)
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

    private fun read(target: File, key: String): FileEditState? = runCatching {
        if (!target.exists()) return null
        val saved = JSONObject(String(AtomicFile(target).readFully()))
        if (saved.getString("key") != key) return null
        val original = WorkspaceFileRevision(
            path = saved.getString("path"), text = saved.getString("text"), version = saved.getString("version"),
            encoding = saved.getString("encoding"), bom = saved.getBoolean("bom"), lineEnding = saved.getString("lineEnding"),
        )
        FileEditState(original, saved.getString("draft"))
    }.onFailure { GoatCoreLog.w("Unsaved file text could not be read", it) }.getOrNull()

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
            folder = null
        }
    }
}
