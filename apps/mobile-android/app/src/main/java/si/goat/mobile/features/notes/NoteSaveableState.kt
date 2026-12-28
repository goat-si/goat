package si.goat.mobile.features.notes

import androidx.compose.runtime.saveable.Saver
import androidx.compose.runtime.saveable.listSaver
import java.io.ByteArrayOutputStream
import java.util.zip.DeflaterOutputStream
import java.util.zip.InflaterInputStream

/**
 * Saveable editor state for [NoteDestination] so activity recreation (rotation, theme switch)
 * preserves unsaved body edits, cursor/selection, status, editing/dirty flags, base revision,
 * continuing-save snapshot, and the create-session marker of an unsaved new note.
 */
data class NoteEditorSavedState(
    val body: String = "",
    val selectionStart: Int = body.length,
    val selectionEnd: Int = body.length,
    val status: NoteStatus = NoteStatus.IDEA,
    val editing: Boolean = false,
    val dirty: Boolean = false,
    val hasSnapshot: Boolean = false,
    val baseRevision: String? = null,
    val createSessionMarker: String? = null,
    val showSourceInToolbar: Boolean = true,
    val noteTitle: String? = null,
    val savedSnapshotBody: String? = null,
    val savedSnapshotStatus: NoteStatus? = null,
) {
    val isCreate: Boolean get() = createSessionMarker != null

    val savedSnapshot: NoteSavedSnapshot?
        get() = savedSnapshotBody?.let { NoteSavedSnapshot(it, savedSnapshotStatus) }

    fun withBody(
        text: String,
        selectionStart: Int = text.length,
        selectionEnd: Int = selectionStart,
        markDirty: Boolean = false,
    ): NoteEditorSavedState = copy(
        body = text,
        selectionStart = selectionStart.coerceIn(0, text.length),
        selectionEnd = selectionEnd.coerceIn(0, text.length),
        dirty = if (markDirty) true else dirty,
    )

    fun withDocument(document: NoteDocumentItem): NoteEditorSavedState = copy(
        hasSnapshot = true,
        body = document.body,
        selectionStart = document.body.length,
        selectionEnd = document.body.length,
        status = document.status,
        baseRevision = document.revision,
        noteTitle = document.title,
    )

    fun withRestoredOutboxRow(row: NoteOutboxRow): NoteEditorSavedState = copy(
        hasSnapshot = true,
        body = row.body,
        selectionStart = row.body.length,
        selectionEnd = row.body.length,
        status = row.status ?: NoteStatus.IDEA,
        baseRevision = row.baseRevision,
        noteTitle = row.current?.title ?: noteTitle,
    )

    companion object {
        fun initial(
            environmentId: String,
            path: String,
            row: NoteOutboxRow?,
        ): NoteEditorSavedState {
            val createMarker = NotesCreateSession.consumeCreatingMarker(environmentId, path)
            val initialBody = row?.body.orEmpty()
            val isCreateInitial = createMarker != null
            return NoteEditorSavedState(
                body = initialBody,
                selectionStart = initialBody.length,
                selectionEnd = initialBody.length,
                status = row?.status ?: NoteStatus.IDEA,
                editing = isCreateInitial,
                dirty = false,
                hasSnapshot = row != null || isCreateInitial,
                baseRevision = row?.baseRevision,
                createSessionMarker = createMarker,
                showSourceInToolbar = true,
                noteTitle = row?.current?.title,
            )
        }
    }
}

private fun noteStatusFromWire(wire: String?): NoteStatus? =
    wire?.let { raw -> NoteStatus.entries.find { it.wireName == raw } }

/** A text from this length on is packed in the saved state. */
private const val PACK_FROM_CHARS = 8_000

/**
 * Android ends the app when the saved state of the activity is over about 500 KB, and a character takes two bytes there. A long note
 * is saved as deflated UTF-8, a short one as it is.
 */
private fun packed(text: String?): Any? {
    if (text == null || text.length < PACK_FROM_CHARS) return text
    return ByteArrayOutputStream().also { out -> DeflaterOutputStream(out).use { it.write(text.toByteArray()) } }.toByteArray()
}

private fun unpacked(saved: Any?): String? = when (saved) {
    is ByteArray -> InflaterInputStream(saved.inputStream()).use { it.readBytes() }.decodeToString()
    else -> saved as? String
}

/**
 * Bundle-safe [Saver] for [NoteEditorSavedState] (emits only String?, ByteArray, Int, and Boolean values).
 */
val NoteEditorSavedStateSaver: Saver<NoteEditorSavedState, Any> = listSaver(
    save = { state ->
        listOf(
            packed(state.body),
            state.selectionStart,
            state.selectionEnd,
            state.status.wireName,
            state.editing,
            state.dirty,
            state.hasSnapshot,
            state.baseRevision,
            state.createSessionMarker,
            state.showSourceInToolbar,
            state.noteTitle,
            packed(state.savedSnapshotBody),
            state.savedSnapshotStatus?.wireName,
        )
    },
    restore = { raw ->
        if (raw.size < 13) return@listSaver null
        val body = unpacked(raw[0]) ?: ""
        val selectionStart = ((raw[1] as? Int) ?: body.length).coerceIn(0, body.length)
        val selectionEnd = ((raw[2] as? Int) ?: selectionStart).coerceIn(0, body.length)
        val status = noteStatusFromWire(raw[3] as? String) ?: NoteStatus.IDEA
        val editing = raw[4] as? Boolean ?: false
        val dirty = raw[5] as? Boolean ?: false
        val hasSnapshot = raw[6] as? Boolean ?: false
        val baseRevision = raw[7] as? String
        val createSessionMarker = raw[8] as? String
        val showSourceInToolbar = raw[9] as? Boolean ?: true
        val noteTitle = raw[10] as? String
        val savedSnapshotBody = unpacked(raw[11])
        val savedSnapshotStatus = noteStatusFromWire(raw[12] as? String)
        NoteEditorSavedState(
            body = body,
            selectionStart = selectionStart,
            selectionEnd = selectionEnd,
            status = status,
            editing = editing,
            dirty = dirty,
            hasSnapshot = hasSnapshot,
            baseRevision = baseRevision,
            createSessionMarker = createSessionMarker,
            showSourceInToolbar = showSourceInToolbar,
            noteTitle = noteTitle,
            savedSnapshotBody = savedSnapshotBody,
            savedSnapshotStatus = savedSnapshotStatus,
        )
    },
)

/**
 * Saveable selection and retry state for [NoteStartWorkDestination] so rotation or theme switches
 * keep the chosen node, project, model, frozen retry attempt, and launch error banner.
 */
data class NoteStartWorkSavedState(
    val selectedHost: String? = null,
    val selectedTarget: NoteWorkTarget? = null,
    val selectedModel: NoteModelSelection? = null,
    val attempt: NoteWorkAttempt,
    val error: String? = null,
)

private const val TARGET_KIND_HUB = "hub"
private const val TARGET_KIND_HOST = "host"

private fun encodeWorkTarget(target: NoteWorkTarget?): Triple<String?, String?, String?> = when (target) {
    null -> Triple(null, null, null)
    is NoteWorkTarget.Hub -> Triple(TARGET_KIND_HUB, target.projectId, null)
    is NoteWorkTarget.Host -> Triple(TARGET_KIND_HOST, target.host, target.projectPath)
}

private fun decodeWorkTarget(kind: String?, first: String?, second: String?): NoteWorkTarget? = when (kind) {
    TARGET_KIND_HUB -> first?.let { NoteWorkTarget.Hub(it) }
    TARGET_KIND_HOST -> if (first != null && second != null) NoteWorkTarget.Host(first, second) else null
    else -> null
}

/**
 * Bundle-safe [Saver] for [NoteStartWorkSavedState].
 */
val NoteStartWorkSavedStateSaver: Saver<NoteStartWorkSavedState, Any> = listSaver(
    save = { state ->
        val (targetKind, targetFirst, targetSecond) = encodeWorkTarget(state.selectedTarget)
        val input = state.attempt.input
        val (inputTargetKind, inputTargetFirst, inputTargetSecond) = encodeWorkTarget(input?.target)
        listOf(
            state.selectedHost,
            targetKind,
            targetFirst,
            targetSecond,
            state.selectedModel?.instanceId,
            state.selectedModel?.model,
            state.attempt.requestId,
            state.attempt.ambiguous,
            input?.path,
            input?.requestId,
            inputTargetKind,
            inputTargetFirst,
            inputTargetSecond,
            input?.modelSelection?.instanceId,
            input?.modelSelection?.model,
            state.error,
        )
    },
    restore = { raw ->
        if (raw.size < 16) return@listSaver null
        val selectedHost = raw[0] as? String
        val selectedTarget = decodeWorkTarget(raw[1] as? String, raw[2] as? String, raw[3] as? String)
        val selectedModelInstance = raw[4] as? String
        val selectedModelName = raw[5] as? String
        val selectedModel = if (selectedModelInstance != null && selectedModelName != null) {
            NoteModelSelection(selectedModelInstance, selectedModelName)
        } else {
            null
        }
        val requestId = raw[6] as? String ?: return@listSaver null
        val ambiguous = raw[7] as? Boolean ?: false
        val inputPath = raw[8] as? String
        val inputRequestId = raw[9] as? String
        val inputTarget = decodeWorkTarget(raw[10] as? String, raw[11] as? String, raw[12] as? String)
        val inputModelInstance = raw[13] as? String
        val inputModelName = raw[14] as? String
        val inputModel = if (inputModelInstance != null && inputModelName != null) {
            NoteModelSelection(inputModelInstance, inputModelName)
        } else {
            null
        }
        val input = if (inputPath != null && inputRequestId != null && inputTarget != null) {
            NoteStartWorkRequest(
                path = inputPath,
                requestId = inputRequestId,
                target = inputTarget,
                modelSelection = inputModel,
            )
        } else {
            null
        }
        val error = raw[15] as? String
        NoteStartWorkSavedState(
            selectedHost = selectedHost,
            selectedTarget = selectedTarget,
            selectedModel = selectedModel,
            attempt = NoteWorkAttempt(requestId = requestId, input = input, ambiguous = ambiguous),
            error = error,
        )
    },
)

/**
 * Saveable state for [NotesDestination] so rotation keeps the chosen hub, new-note path input,
 * and validation error even if the workspace hosts list reloads asynchronously.
 */
data class NotesIndexSavedState(
    val selectedEnvironmentId: String? = null,
    val draftEnvironmentId: String? = null,
    val draftPath: String = "",
    val validationError: String? = null,
)

/**
 * Bundle-safe [Saver] for [NotesIndexSavedState].
 */
val NotesIndexSavedStateSaver: Saver<NotesIndexSavedState, Any> = listSaver(
    save = { state ->
        listOf(
            state.selectedEnvironmentId,
            state.draftEnvironmentId,
            state.draftPath,
            state.validationError,
        )
    },
    restore = { raw ->
        if (raw.size < 4) return@listSaver null
        NotesIndexSavedState(
            selectedEnvironmentId = raw[0] as? String,
            draftEnvironmentId = raw[1] as? String,
            draftPath = raw[2] as? String ?: "",
            validationError = raw[3] as? String,
        )
    },
)
