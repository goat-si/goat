package si.goat.mobile.features.devtools.files

import java.util.UUID
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc

/** A text file as the computer has it, with what a save sends back (goat2_contracts::WorkspaceFile). */
data class WorkspaceFileRevision(
    val path: String,
    /** Its line ends are all "\n" here; the computer writes the ones of [lineEnding] back. */
    val text: String,
    /** Sent as expectedVersion, so a save never overwrites a change this phone has not seen. */
    val version: String,
    val encoding: String,
    val bom: Boolean,
    val lineEnding: String,
) {
    companion object {
        /** A text field with more than this is too slow to type in. */
        const val MAX_EDIT_CHARS = 200_000
        private val WRITABLE_LINE_ENDINGS = setOf("lf", "crlf", "cr")

        /**
         * The file of a workspace_read_file answer, or null when a save could not write it back as it was: only a part came,
         * or its encoding or mixed line ends would be lost (write_file.rs encode).
         */
        fun parse(path: String, rawJson: String): WorkspaceFileRevision? {
            val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return null
            val file = root.optJSONObject("workspaceFile") ?: root
            val format = file.optJSONObject("textFormat") ?: return null
            val version = file.opt("version") as? String ?: return null
            val contents = file.opt("contents") as? String ?: return null
            val encoding = format.optString("encoding")
            val lineEnding = format.optString("lineEnding")
            val whole = !file.optBoolean("truncated", false) && file.optBoolean("exists", true)
            if (!whole || version.isEmpty() || encoding != "utf-8" || lineEnding !in WRITABLE_LINE_ENDINGS) return null
            if (WorkspaceFilePaths.isAbsolute(path) || contents.length > MAX_EDIT_CHARS) return null
            return WorkspaceFileRevision(
                path = path,
                text = contents.replace("\r\n", "\n").replace('\r', '\n'),
                version = version,
                encoding = encoding,
                bom = format.optBoolean("bom", false),
                lineEnding = lineEnding,
            )
        }
    }
}

/** Why a save did not go through, and what is on the computer now. */
sealed interface FileSaveConflict {
    /** Somebody else saved the file. [latest] is null when it can no longer be edited here. */
    data class Changed(val latest: WorkspaceFileRevision?) : FileSaveConflict
    data object Deleted : FileSaveConflict
}

data class FileEditState(
    val original: WorkspaceFileRevision,
    val draft: String,
    val isSaving: Boolean = false,
    val error: String? = null,
    val conflict: FileSaveConflict? = null,
    /** The person asked to leave with unsaved text. */
    val confirmsDiscard: Boolean = false,
) {
    val isDirty: Boolean get() = draft != original.text
}

/** Edits one text file and saves it with workspace_write_file (WEB components/files/useFileSaveCoordinator.ts). */
internal class FileEditor(
    private val scope: () -> CoroutineScope,
    private val rpc: () -> LiveViewHostRpc?,
    private val target: () -> LiveFilesTarget,
    private val onSaved: (path: String) -> Unit,
) {
    private val _state = MutableStateFlow<FileEditState?>(null)
    val state: StateFlow<FileEditState?> = _state.asStateFlow()

    /** Only the workspace of a thread can be written: workspace_write_file requires a threadId. */
    fun canEdit(revision: WorkspaceFileRevision?): Boolean = revision != null && rpc() != null && target().rawThreadId != null

    fun open(revision: WorkspaceFileRevision?) {
        if (revision != null && canEdit(revision)) _state.value = FileEditState(revision, revision.text)
    }

    /** Opens the editor again with text that was not saved when its screen went away, for example through a notification. */
    fun resume(revision: WorkspaceFileRevision?) {
        if (_state.value != null || !canEdit(revision)) return
        FileEditDrafts.of(key(revision!!.path))?.let { _state.value = it }
    }

    fun update(draft: String) = _state.update { editing ->
        if (editing == null || editing.isSaving) editing else editing.copy(draft = draft, error = null).also(::keep)
    }

    private fun key(path: String): String = target().let { listOf(it.transportEnvId, it.machineRef?.toString(), it.rawThreadId, path).joinToString("\u0000") }

    private fun keep(editing: FileEditState) = FileEditDrafts.put(key(editing.original.path), editing.takeIf { it.isDirty })

    /** Closes the editor, after a question when there is unsaved text. */
    fun requestClose() = _state.update {
        when {
            it == null || it.isSaving -> it
            it.isDirty -> it.copy(confirmsDiscard = true)
            else -> null
        }
    }

    fun keepEditing() = _state.update { it?.copy(confirmsDiscard = false, conflict = null) }

    fun discard() {
        val editing = _state.value ?: return
        if (editing.isSaving) return
        FileEditDrafts.put(key(editing.original.path), null)
        _state.value = null
    }

    fun save() {
        val editing = _state.value ?: return
        if (editing.isDirty && editing.conflict == null) write(editing, editing.original.version)
    }

    /** Drops the edit and shows what is on the computer now. */
    fun useLatest() {
        val latest = (_state.value?.conflict as? FileSaveConflict.Changed)?.latest ?: return
        FileEditDrafts.put(key(latest.path), null)
        _state.value = FileEditState(latest, latest.text)
    }

    /** Saves over the change the person was told about, and only that one: a newer change is another conflict. */
    fun overwrite() {
        val editing = _state.value ?: return
        when (val conflict = editing.conflict) {
            is FileSaveConflict.Changed -> conflict.latest?.let { write(editing, it.version) }
            FileSaveConflict.Deleted -> write(editing, expectedVersion = null)
            null -> Unit
        }
    }

    private fun write(editing: FileEditState, expectedVersion: String?) {
        if (editing.isSaving) return
        val rpc = rpc() ?: return
        val file = editing.original
        val started = editing.copy(isSaving = true, error = null, conflict = null)
        _state.value = started
        scope().launch {
            val where = target()
            val format = JSONObject().put("encoding", file.encoding).put("bom", file.bom).put("lineEnding", file.lineEnding)
            val params = where.params().put("relativePath", file.path).put("contents", editing.draft).put("textFormat", format)
            expectedVersion?.let { params.put("expectedVersion", it) }
            val next = recreatedMeanwhile(rpc, where, started, expectedVersion)
                ?: when (val written = rpc.performLiveViewRpc(where.transportEnvId, METHOD_WORKSPACE_WRITE_FILE, params, freshId())) {
                    is CoreValueResult.Success -> null
                    is CoreValueResult.Failure -> afterRefusal(rpc, where, started, written)
                }
            if (next == null) FileEditDrafts.put(key(file.path), null)
            if (_state.value != started) return@launch
            _state.value = next
            if (next == null) onSaved(file.path)
        }
    }

    /** A write without a version replaces what is there, so a file that is back is a conflict and not a new file. */
    private suspend fun recreatedMeanwhile(rpc: LiveViewHostRpc, where: LiveFilesTarget, editing: FileEditState, version: String?): FileEditState? {
        if (version != null) return null
        val params = where.params().put("relativePath", editing.original.path)
        val open = editing.copy(isSaving = false)
        return when (val read = rpc.performLiveViewRpc(where.transportEnvId, METHOD_WORKSPACE_READ_FILE, params, freshId())) {
            is CoreValueResult.Success -> open.copy(conflict = FileSaveConflict.Changed(WorkspaceFileRevision.parse(editing.original.path, read.value)))
            // Only a file that is still gone may be written without a version.
            is CoreValueResult.Failure -> when {
                isDeleted(read) -> null
                WorkspaceFileRichSupport.isBinaryRefusal(read) -> open.copy(conflict = FileSaveConflict.Changed(latest = null))
                else -> open.copy(error = read.message)
            }
        }
    }

    /** Null when the text is on the computer after all: the answer to an earlier save can get lost. */
    private suspend fun afterRefusal(
        rpc: LiveViewHostRpc,
        where: LiveFilesTarget,
        editing: FileEditState,
        failure: CoreValueResult.Failure,
    ): FileEditState? {
        val open = editing.copy(isSaving = false)
        if (isDeleted(failure)) return open.copy(conflict = FileSaveConflict.Deleted)
        if (!isChanged(failure)) return open.copy(error = failure.message)
        val params = where.params().put("relativePath", editing.original.path)
        return when (val read = rpc.performLiveViewRpc(where.transportEnvId, METHOD_WORKSPACE_READ_FILE, params, freshId())) {
            is CoreValueResult.Failure ->
                if (isDeleted(read)) open.copy(conflict = FileSaveConflict.Deleted) else open.copy(error = read.message)
            is CoreValueResult.Success -> {
                val latest = WorkspaceFileRevision.parse(editing.original.path, read.value)
                if (latest?.text == editing.draft) null else open.copy(conflict = FileSaveConflict.Changed(latest))
            }
        }
    }

    private fun freshId() = "crq-" + UUID.randomUUID()

    companion object {
        const val METHOD_WORKSPACE_WRITE_FILE = "workspace_write_file"
        private const val METHOD_WORKSPACE_READ_FILE = "workspace_read_file"

        // The shared client passes on the code and the message of a refusal, without the reason (file_io.rs to_command_error).
        private val CHANGED = Regex("changed_on_disk|changed on disk", RegexOption.IGNORE_CASE)
        private val DELETED = Regex("deleted_on_disk|deleted on disk", RegexOption.IGNORE_CASE)

        fun isChanged(failure: CoreValueResult.Failure): Boolean =
            failure.errorCode in setOf("conflict", "changed_on_disk") || CHANGED.containsMatchIn(failure.message)

        fun isDeleted(failure: CoreValueResult.Failure): Boolean =
            failure.errorCode == "deleted_on_disk" || DELETED.containsMatchIn(failure.message)
    }
}

/** Unsaved text of edited files while the app runs, newest last. */
internal object FileEditDrafts {
    private const val MAX = 20
    private val drafts = LinkedHashMap<String, FileEditState>()

    @Synchronized
    fun of(key: String): FileEditState? = drafts[key]?.copy(isSaving = false, error = null, conflict = null, confirmsDiscard = false)

    @Synchronized
    fun put(key: String, editing: FileEditState?) {
        drafts.remove(key)
        if (editing == null) return
        drafts[key] = editing
        if (drafts.size > MAX) drafts.remove(drafts.keys.first())
    }
}

/** The folder, thread and machine every workspace call names. */
internal fun LiveFilesTarget.params(): JSONObject = JSONObject().put("cwd", cwd).also { params ->
    rawThreadId?.let { params.put("threadId", it) }
    machineRef?.let { params.put("machine", it) }
}
