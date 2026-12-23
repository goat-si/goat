package si.goat.mobile.features.notes

/** Note workflow status matching RN `@goat2/contracts` `NoteStatus`. */
enum class NoteStatus(val wireName: String) {
    IDEA("idea"),
    DOING("doing"),
    DONE("done"),
}

/** Author of the last note update (`@goat2/contracts` `NoteAuthor`). */
enum class NoteAuthor(val wireName: String) {
    USER("user"),
    AGENT("agent"),
}

/** Latest run result attached to a note-linked thread (`@goat2/contracts` `ThreadResult`). */
data class NoteThreadResult(
    val runStatus: String,
    val outcome: String? = null,
    val summary: String? = null,
)

/** A thread started from a note (`@goat2/contracts` `NoteThreadLink`). `host` is null for this hub. */
data class NoteThreadLink(
    val threadId: String,
    val host: String? = null,
    val lastResult: NoteThreadResult? = null,
)

/** Summary row returned by `notes.list` / `notes.subscribe` (`@goat2/contracts` `NoteSummary`). */
data class NoteSummaryItem(
    val path: String,
    val folder: String?,
    val title: String,
    val status: NoteStatus,
    val pinned: Boolean = false,
    val preview: String = "",
    val threads: List<NoteThreadLink> = emptyList(),
    val updatedBy: NoteAuthor? = null,
    val revision: String,
    val updatedAt: String,
    val size: Int = 0,
)

/** Full markdown note document returned by `notes.read` / `notes.write` (`@goat2/contracts` `NoteDocument`). */
data class NoteDocumentItem(
    val path: String,
    val folder: String?,
    val title: String,
    val status: NoteStatus,
    val pinned: Boolean = false,
    val preview: String = "",
    val threads: List<NoteThreadLink> = emptyList(),
    val updatedBy: NoteAuthor? = null,
    val revision: String,
    val updatedAt: String,
    val size: Int = 0,
    val body: String,
) {
    fun toSummary(): NoteSummaryItem = NoteSummaryItem(
        path = path,
        folder = folder,
        title = title,
        status = status,
        pinned = pinned,
        preview = preview,
        threads = threads,
        updatedBy = updatedBy,
        revision = revision,
        updatedAt = updatedAt,
        size = size,
    )
}

/** Feed state for one hub (`apps/mobile/src/features/notes/notes-model.ts` `NotesFeed`). */
data class NotesFeedSnapshot(
    val notes: List<NoteSummaryItem>,
    val folders: List<String> = emptyList(),
    val truncated: Boolean = false,
    val error: String? = null,
)

/** Write payload for `notes.write` (`@goat2/contracts` `NotesWriteInput`). */
data class NoteWriteRequest(
    val path: String,
    val body: String,
    val status: NoteStatus? = null,
    val baseRevision: String? = null,
)

/** Structured outcome of `notes.write` (distinguishes revision conflict and create-exists race). */
sealed interface NoteWriteOutcome {
    data class Saved(val note: NoteDocumentItem) : NoteWriteOutcome
    data class Conflict(val current: NoteDocumentItem) : NoteWriteOutcome
    data object Exists : NoteWriteOutcome
}

/** Structured outcome of `notes.delete` (distinguishes revision conflict from deletion). */
sealed interface NoteDeleteOutcome {
    data class Deleted(val path: String) : NoteDeleteOutcome
    data class Conflict(val current: NoteDocumentItem) : NoteDeleteOutcome
}

/** Where work started from a note runs (`@goat2/contracts` `NoteWorkTarget`). */
sealed interface NoteWorkTarget {
    data class Hub(val projectId: String) : NoteWorkTarget
    data class Host(val host: String, val projectPath: String) : NoteWorkTarget
}

data class NoteHubProject(
    val projectId: String,
    val title: String,
    val workspaceRoot: String,
)

enum class NoteRemoteHostKind {
    LINKED,
    SSH,
}

data class NoteRemoteHost(
    val host: String,
    val label: String,
    val kind: NoteRemoteHostKind,
)

data class NoteRemoteProject(
    val title: String,
    val path: String,
)

data class NoteWorkTargetsSnapshot(
    val hubProjects: List<NoteHubProject>,
    val hosts: List<NoteRemoteHost>,
)

data class NoteModelSelection(
    val instanceId: String,
    val model: String,
)

data class NoteModelOption(
    val key: String,
    val providerKey: String,
    val providerLabel: String,
    val label: String,
    val selection: NoteModelSelection,
    val isUnavailable: Boolean = false,
)

data class NoteStartWorkRequest(
    val path: String,
    val requestId: String,
    val target: NoteWorkTarget,
    val modelSelection: NoteModelSelection? = null,
)

sealed interface NoteStartWorkOutcome {
    data class Started(
        val note: NoteDocumentItem,
        val threadId: String,
        val host: String?,
    ) : NoteStartWorkOutcome

    data class Ambiguous(val message: String) : NoteStartWorkOutcome
}

data class NotesEnvironmentAccess(
    val canWrite: Boolean,
    val connected: Boolean,
    val knownEnvironment: Boolean,
    val models: List<NoteModelOption> = emptyList(),
    /** False when the computer has no notes service, which hides every Notes entry. */
    val isServed: Boolean = true,
)

data class NoteFileMintResult(
    val url: String,
    val expiresAtEpochMs: Long,
)

enum class NoteOutboxState {
    PENDING,
    CONFLICT,
}

data class NoteSentEdit(
    val body: String,
    val status: NoteStatus?,
    val baseRevision: String?,
    val localUpdatedAt: Long,
)

/** Local draft row persisted across app restarts (`@goat2/client/runtime/notes/outbox.ts` `NoteOutboxRow`). */
data class NoteOutboxRow(
    val environmentId: String,
    val path: String,
    val body: String,
    val status: NoteStatus?,
    val baseRevision: String?,
    val localUpdatedAt: Long,
    val state: NoteOutboxState = NoteOutboxState.PENDING,
    val current: NoteDocumentItem? = null,
    val inFlight: NoteSentEdit? = null,
)
