package si.goat.mobile.features.notes

import java.text.Normalizer
import si.goat.mobile.core.NoteModelSelection
import si.goat.mobile.core.NoteOutboxRow
import si.goat.mobile.core.NoteOutboxState
import si.goat.mobile.core.NoteStartWorkRequest
import si.goat.mobile.core.NoteStatus
import si.goat.mobile.core.NoteSummaryItem
import si.goat.mobile.core.NoteThreadLink
import si.goat.mobile.core.NoteWorkTarget
import si.goat.mobile.navigation.GoatRouteParams

/** RN route param keys for `NoteConflict` and `NoteStartWork` (`Stack.tsx:693-705`). */
object NoteRouteParamKeys {
    const val ENVIRONMENT_ID = "environmentId"
    const val PATH = "path"
}

fun noteRouteParams(environmentId: String, path: String): GoatRouteParams = GoatRouteParams(
    mapOf(
        NoteRouteParamKeys.ENVIRONMENT_ID to environmentId,
        NoteRouteParamKeys.PATH to path,
    ),
)

/**
 * Tracks newly created paths opened from `NotesDestination` (`create = true` in RN
 * `NotesRouteScreen.tsx:106`) without modifying `GoatRoute.Note`.
 *
 * Each [markCreating] issues a unique marker token; [consumeCreatingMarker] consumes it once on
 * initial entry and returns [restoredMarker] idempotently across activity recreation.
 */
object NotesCreateSession {
    private val lock = Any()
    private val pendingCreates = mutableMapOf<Pair<String, String>, String>()
    private var nextTokenId = 0L

    fun markCreating(environmentId: String, path: String): String =
        synchronized(lock) {
            val token = "note-create-${++nextTokenId}"
            pendingCreates[environmentId to path] = token
            token
        }

    fun consumeCreating(environmentId: String, path: String): Boolean =
        consumeCreatingMarker(environmentId, path) != null

    /**
     * Returns [restoredMarker] immediately when recreating a saved create-session screen, or
     * consumes and returns the pending marker once when entering the screen for the first time.
     */
    fun consumeCreatingMarker(
        environmentId: String,
        path: String,
        restoredMarker: String? = null,
    ): String? {
        if (restoredMarker != null) return restoredMarker
        return synchronized(lock) { pendingCreates.remove(environmentId to path) }
    }
}

/**
 * Process-scoped store matching RN `NoteStartWorkRouteScreen.tsx:24` (`const attempts = new Map()`),
 * so re-opening Start work keeps an unfinished or ambiguous retry attempt.
 */
object NotesWorkAttemptStore {
    private val lock = Any()
    private val attempts = mutableMapOf<Pair<String, String>, NoteWorkAttempt>()

    fun getOrCreate(environmentId: String, path: String, newRequestId: () -> String): NoteWorkAttempt =
        synchronized(lock) {
            attempts.getOrPut(environmentId to path) { beginNoteWorkAttempt(newRequestId()) }
        }

    fun put(environmentId: String, path: String, attempt: NoteWorkAttempt) {
        synchronized(lock) { attempts[environmentId to path] = attempt }
    }

    fun remove(environmentId: String, path: String) {
        synchronized(lock) { attempts.remove(environmentId to path) }
    }
}

private const val NOTE_PATH_MAX_LENGTH = 300
private const val NOTE_FOLDER_MAX_LENGTH = 120
private val INVALID_SEGMENT_CHARS = Regex("[\\u0000-\\u001f\\u007f\\\\/:]")
private val FIRST_HEADING_REGEX = Regex("^#\\s+(.+)$", RegexOption.MULTILINE)

private fun isNoteSegment(segment: String): Boolean =
    segment.isNotEmpty() &&
        !segment.startsWith(".") &&
        segment.trim() == segment &&
        !INVALID_SEGMENT_CHARS.containsMatchIn(segment)

private fun isFolderName(value: String): Boolean =
    value == Normalizer.normalize(value, Normalizer.Form.NFC) &&
        value.length <= NOTE_FOLDER_MAX_LENGTH &&
        isNoteSegment(value)

/**
 * Validates and canonicalizes a user-entered note path according to `@goat2/contracts` `NotePath`
 * (`packages/contracts/src/notes.ts:26-60`). Returns the NFC canonical path or null if invalid.
 */
fun validateNotePath(rawPath: String): String? {
    val canonical = Normalizer.normalize(rawPath.trim(), Normalizer.Form.NFC)
    if (canonical.length > NOTE_PATH_MAX_LENGTH || !canonical.endsWith(".md")) return null
    val segments = canonical.split("/")
    if (segments.size > 2) return null
    if (segments.size == 2 && !isFolderName(segments[0])) return null
    val file = segments.lastOrNull().orEmpty()
    if (file.length <= ".md".length) return null
    if (!segments.all(::isNoteSegment)) return null
    return canonical
}

enum class NoteSyncState {
    SYNCED,
    PENDING,
    SYNCING,
    CONFLICT,
}

data class NoteListRow(
    val path: String,
    val title: String,
    val folder: String?,
    val status: NoteStatus,
    val pinned: Boolean,
    val preview: String,
    val updatedAt: String,
    val sync: NoteSyncState,
    val group: String,
)

fun noteSyncState(row: NoteOutboxRow? = null): NoteSyncState = when {
    row == null -> NoteSyncState.SYNCED
    row.state == NoteOutboxState.CONFLICT -> NoteSyncState.CONFLICT
    row.inFlight != null -> NoteSyncState.SYNCING
    else -> NoteSyncState.PENDING
}

fun noteSyncLabel(state: NoteSyncState): String? = when (state) {
    NoteSyncState.PENDING -> "Saved on this phone · syncs when connected"
    NoteSyncState.SYNCING -> "Syncing…"
    NoteSyncState.CONFLICT -> "Needs your choice"
    NoteSyncState.SYNCED -> null
}

/**
 * Merges hub summaries with local outbox drafts for [environmentId] and sorts identically to RN
 * (`notes-model.ts:23-66`): pinned first, then each folder most recently updated first.
 */
fun noteListRows(
    environmentId: String,
    notes: List<NoteSummaryItem>,
    outbox: List<NoteOutboxRow>,
): List<NoteListRow> {
    val byPath = linkedMapOf<String, NoteListRow>()
    for (note in notes) {
        byPath[note.path] = NoteListRow(
            path = note.path,
            title = note.title,
            folder = note.folder,
            status = note.status,
            pinned = note.pinned,
            preview = note.preview,
            updatedAt = note.updatedAt,
            sync = NoteSyncState.SYNCED,
            group = if (note.pinned) "Pinned" else (note.folder ?: "Notes"),
        )
    }
    for (row in outbox) {
        if (row.environmentId != environmentId) continue
        val previous = byPath[row.path]
        val headingTitle = FIRST_HEADING_REGEX.find(row.body)?.groupValues?.get(1)
        val fallbackFileTitle = row.path.substringAfterLast("/").removeSuffix(".md")
        val folder = if ("/" in row.path) row.path.substringBefore("/") else null
        val pinned = previous?.pinned ?: false
        byPath[row.path] = NoteListRow(
            path = row.path,
            title = headingTitle ?: previous?.title ?: fallbackFileTitle,
            folder = folder,
            status = row.status ?: previous?.status ?: NoteStatus.IDEA,
            pinned = pinned,
            preview = previous?.preview ?: "",
            updatedAt = previous?.updatedAt ?: "",
            sync = noteSyncState(row),
            group = if (pinned) "Pinned" else (folder ?: "Notes"),
        )
    }
    return byPath.values.sortedWith(
        Comparator { a, b ->
            val pinCmp = (if (b.pinned) 1 else 0) - (if (a.pinned) 1 else 0)
            if (pinCmp != 0) return@Comparator pinCmp
            if (!a.pinned) {
                val folderCmp = (a.folder ?: "").compareTo(b.folder ?: "")
                if (folderCmp != 0) return@Comparator folderCmp
            }
            val updatedCmp = b.updatedAt.compareTo(a.updatedAt)
            if (updatedCmp != 0) return@Comparator updatedCmp
            a.title.compareTo(b.title)
        },
    )
}

/** Local drafts remain editable offline; delivery always checks a fresh server grant (`notes-model.ts:86`). */
fun canEditNoteDraft(allowed: Boolean, connected: Boolean, knownEnvironment: Boolean): Boolean =
    allowed || (knownEnvironment && !connected)

data class NoteWorkAttempt(
    val requestId: String,
    val input: NoteStartWorkRequest? = null,
    val ambiguous: Boolean = false,
)

fun beginNoteWorkAttempt(requestId: String): NoteWorkAttempt =
    NoteWorkAttempt(requestId = requestId, input = null, ambiguous = false)

/** Freezes the complete launch payload and requestId across retries (`notes-model.ts:74-82`). */
fun captureNoteWorkAttempt(
    attempt: NoteWorkAttempt,
    path: String,
    target: NoteWorkTarget,
    modelSelection: NoteModelSelection? = null,
): NoteWorkAttempt = if (attempt.input != null) {
    attempt
} else {
    attempt.copy(
        input = NoteStartWorkRequest(
            path = path,
            requestId = attempt.requestId,
            target = target,
            modelSelection = modelSelection,
        ),
    )
}

private fun normalizeEnumToken(raw: String): String =
    raw.trim().lowercase().replace(Regex("[\\s-]+"), "_")

private fun humanizeUnknownToken(raw: String): String {
    val cleaned = raw.trim().replace(Regex("[_-]+"), " ").replace(Regex("\\s+"), " ")
    if (cleaned.isEmpty()) return ""
    return cleaned.lowercase().replaceFirstChar { it.uppercaseChar() }
}

private val RAW_TOKEN_REGEX = Regex("^[a-z0-9]+(?:[_-][a-z0-9]+)*$", RegexOption.IGNORE_CASE)

/** Mirrors RN `localizeNoteStatus` (`statusLabels.ts:23-41`). */
fun localizeNoteStatus(status: NoteStatus): String = when (status) {
    NoteStatus.IDEA -> "idea"
    NoteStatus.DOING -> "doing"
    NoteStatus.DONE -> "done"
}

/** Mirrors RN `localizeThreadStatus` (`statusLabels.ts:47-98`). */
fun localizeThreadStatus(status: String): String = when (normalizeEnumToken(status)) {
    "running" -> "Running"
    "working", "in_progress", "active" -> "Working"
    "idle" -> "Idle"
    "waiting" -> "Waiting"
    "pending" -> "Pending"
    "queued" -> "Queued"
    "starting" -> "Starting"
    "completed", "succeeded", "success" -> "Completed"
    "done" -> "Done"
    "failed" -> "Failed"
    "error" -> "Error"
    "cancelled", "canceled" -> "Cancelled"
    "interrupted" -> "Interrupted"
    "stopped" -> "Stopped"
    "paused" -> "Paused"
    "blocked" -> "Blocked"
    "needs_attention", "needs_you", "needs_human", "needs_input" -> "Needs you"
    "expired" -> "Expired"
    "declined" -> "Declined"
    "approved" -> "Approved"
    else -> humanizeUnknownToken(status)
}

/** Mirrors RN `localizeRunOutcome` (`statusLabels.ts:289-318`). */
fun localizeRunOutcome(outcome: String): String = when (normalizeEnumToken(outcome)) {
    "success", "succeeded", "ok", "completed", "done" -> "Completed"
    "failed", "failure", "error" -> "Failed"
    "cancelled", "canceled" -> "Cancelled"
    "stopped" -> "Stopped"
    "interrupted" -> "Interrupted"
    "blocked" -> "Blocked"
    "needs_human", "needs_input", "needs_you" -> "Needs you"
    "noop", "no_op" -> "No changes"
    else -> if (RAW_TOKEN_REGEX.matches(outcome.trim())) humanizeUnknownToken(outcome) else outcome.trim()
}

data class NoteThreadPresentation(
    val label: String,
    val status: String,
)

/** Mirrors RN `noteThreadPresentation` (`notes-model.ts:112-133`). */
fun noteThreadPresentation(link: NoteThreadLink, title: String?): NoteThreadPresentation {
    val threadTitle = title?.trim()?.takeIf { it.isNotEmpty() } ?: "Thread"
    val hostLabel = link.host ?: "This hub"
    val status = link.lastResult?.let { result ->
        val outcomeLabel = result.outcome?.let(::localizeRunOutcome) ?: "No result reported"
        "${localizeThreadStatus(result.runStatus)} · $outcomeLabel"
    } ?: "No result yet"
    return NoteThreadPresentation(label = "$threadTitle · $hostLabel", status = status)
}

enum class NoteDiffLineKind {
    UNCHANGED,
    ADDED,
    REMOVED,
}

data class NoteDiffLine(
    val text: String,
    val kind: NoteDiffLineKind,
)

data class NoteLineDiff(
    val phone: List<NoteDiffLine>,
    val hub: List<NoteDiffLine>,
    val wholeBlock: Boolean,
)

private const val MAX_LCS_CELLS = 250_000
private const val MAX_DIFF_LINES = 2_000
private const val MAX_DIFF_CHARACTERS = 128_000

/** Exact Kotlin port of `packages/client-runtime/src/notes/line-diff.ts` `diffNoteLines`. */
fun diffNoteLines(phoneBody: String, hubBody: String): NoteLineDiff {
    val phone = if (phoneBody.isEmpty()) emptyList() else phoneBody.split("\n", limit = MAX_DIFF_LINES + 1)
    val hub = if (hubBody.isEmpty()) emptyList() else hubBody.split("\n", limit = MAX_DIFF_LINES + 1)
    if (
        phoneBody.length + hubBody.length > MAX_DIFF_CHARACTERS ||
        phone.size > MAX_DIFF_LINES ||
        hub.size > MAX_DIFF_LINES ||
        (phone.size.toLong() + 1L) * (hub.size.toLong() + 1L) > MAX_LCS_CELLS
    ) {
        val equal = phoneBody == hubBody
        return NoteLineDiff(
            phone = listOf(NoteDiffLine(phoneBody, if (equal) NoteDiffLineKind.UNCHANGED else NoteDiffLineKind.ADDED)),
            hub = listOf(NoteDiffLine(hubBody, if (equal) NoteDiffLineKind.UNCHANGED else NoteDiffLineKind.REMOVED)),
            wholeBlock = true,
        )
    }
    val width = hub.size + 1
    val lengths = IntArray((phone.size + 1) * width)
    for (p in phone.size - 1 downTo 0) {
        for (h in hub.size - 1 downTo 0) {
            lengths[p * width + h] = if (phone[p] == hub[h]) {
                lengths[(p + 1) * width + h + 1] + 1
            } else {
                maxOf(lengths[(p + 1) * width + h], lengths[p * width + h + 1])
            }
        }
    }
    val phoneLines = mutableListOf<NoteDiffLine>()
    val hubLines = mutableListOf<NoteDiffLine>()
    var p = 0
    var h = 0
    while (p < phone.size || h < hub.size) {
        if (p < phone.size && h < hub.size && phone[p] == hub[h]) {
            phoneLines.add(NoteDiffLine(phone[p++], NoteDiffLineKind.UNCHANGED))
            hubLines.add(NoteDiffLine(hub[h++], NoteDiffLineKind.UNCHANGED))
        } else if (
            p < phone.size &&
            (h == hub.size || lengths[(p + 1) * width + h] >= lengths[p * width + h + 1])
        ) {
            phoneLines.add(NoteDiffLine(phone[p++], NoteDiffLineKind.ADDED))
        } else {
            hubLines.add(NoteDiffLine(hub[h++], NoteDiffLineKind.REMOVED))
        }
    }
    return NoteLineDiff(phone = phoneLines, hub = hubLines, wholeBlock = false)
}

sealed interface NoteEditorSupport {
    data class Live(val lineBreak: String) : NoteEditorSupport
    data class Source(val reason: String) : NoteEditorSupport
}

private val CR_ONLY_REGEX = Regex("\r(?!\n)")
private val STANDALONE_LF_REGEX = Regex("(?:^|[^\r])\n")

/** Mirrors RN `live-editor/note-editor-support.ts:11-23`. */
fun noteEditorSupport(body: String): NoteEditorSupport {
    if (CR_ONLY_REGEX.containsMatchIn(body)) {
        return NoteEditorSupport.Source(
            "This note uses carriage-return line breaks, so it opens as markdown source.",
        )
    }
    val crlf = "\r\n" in body
    if (crlf && STANDALONE_LF_REGEX.containsMatchIn(body)) {
        return NoteEditorSupport.Source(
            "This note mixes Windows and Unix line breaks, so it opens as markdown source.",
        )
    }
    return NoteEditorSupport.Live(if (crlf) "\r\n" else "\n")
}

private val PLAYABLE_MEDIA_REGEX = Regex("\\.(?:mp4|webm|mov|m4v|mp3|wav|ogg|m4a)$", RegexOption.IGNORE_CASE)
private val URL_SCHEME_REGEX = Regex("^[a-z][a-z0-9+.-]*:", RegexOption.IGNORE_CASE)
private val NOTE_ATTACHMENT_PATH_REGEX = Regex("^\\.attachments/[0-9a-f]{16}\\.[a-z0-9]{1,10}$")

/** Mirrors RN `live-editor/note-editor-links.ts:12-16`. */
fun playableMediaLabel(href: String, alt: String): String? {
    val path = href.replace(Regex("[?#].*$"), "")
    if (!PLAYABLE_MEDIA_REGEX.containsMatchIn(path)) return null
    val label = alt.trim().ifEmpty { path.substringAfterLast("/") }
    return "▶ $label"
}

/** Mirrors RN `packages/client-runtime/src/notes/embeds.ts:32-49`. */
fun resolveNoteFilePath(notePath: String, src: String): String? {
    if (URL_SCHEME_REGEX.containsMatchIn(src) || src.startsWith("//")) return null
    val segments = if (src.startsWith("/")) {
        mutableListOf()
    } else {
        notePath.split("/").dropLast(1).toMutableList()
    }
    for (raw in src.split("/")) {
        if (raw.isEmpty() || raw == ".") continue
        val segment = try {
            java.net.URLDecoder.decode(raw.replace("+", "%2B"), Charsets.UTF_8.name())
        } catch (_: IllegalArgumentException) {
            return null
        }
        if (segment == "..") {
            if (segments.isEmpty()) return null
            segments.removeAt(segments.lastIndex)
        } else {
            segments.add(segment)
        }
    }
    val joined = segments.joinToString("/")
    return joined.takeIf { NOTE_ATTACHMENT_PATH_REGEX.matches(it) }
}
