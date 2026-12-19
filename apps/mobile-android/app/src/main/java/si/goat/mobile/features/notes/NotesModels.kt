package si.goat.mobile.features.notes

import java.util.Locale
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/** Maximum characters allowed in a note title (mirrors Rust `MAX_NOTE_TITLE_CHARS`). */
const val MAX_NOTE_TITLE_CHARS: Int = 256

/** Maximum UTF-8 bytes allowed in a note body (`256 KiB`, mirrors Rust `MAX_NOTE_BODY_BYTES`). */
const val MAX_NOTE_BODY_BYTES: Int = 262_144

/** Maximum characters allowed in a single normalized tag (mirrors Rust `MAX_TAG_CHARS`). */
const val MAX_TAG_CHARS: Int = 64

/** Resolution strategy when a note edit conflicts with a newer remote revision. */
enum class NoteConflictResolution(
    val rawValue: String,
    val displayTitle: String,
) {
    KEEP_LOCAL("keep_local", "Keep Local"),
    KEEP_REMOTE("keep_remote", "Keep Remote"),
    SAVE_AS_COPY("save_as_copy", "Save as Copy"),
}

/** Kind of entry tracked in the structured notes & artifacts catalog. */
enum class NoteItemKind(
    val rawValue: String,
    val displayTitle: String,
    val pluralTitle: String,
) {
    NOTE("note", "Note", "Notes"),
    ARTIFACT("artifact", "Artifact", "Artifacts"),
    ;

    val id: String get() = rawValue
}

/** Authoritative committed note or artifact entry synced from the host. */
data class NoteRecord(
    val noteId: String,
    val environmentId: String = "env-local",
    val kind: NoteItemKind,
    val title: String,
    val body: String,
    val tags: List<String> = emptyList(),
    val pinned: Boolean = false,
    val version: Long = 1L,
    val updatedAtMs: Long,
    val contentHash: String? = null,
) {
    val id: String get() = noteId

    companion object {
        val previewCatalog: List<NoteRecord> = listOf(
            NoteRecord(
                noteId = "note-release-checklist",
                kind = NoteItemKind.NOTE,
                title = "GOAT 2 iOS Native Cutover Checklist",
                body = "# Cutover Gates\n\n- Verify Keychain migration under protected data gate\n- Confirm 0xdead10cc SQLite WAL quiesce\n- Check optimistic concurrency on Notes saves",
                tags = listOf("ios", "release", "parity"),
                pinned = true,
                version = 4L,
                updatedAtMs = 1_766_000_400_000L,
                contentHash = "sha256:9f8a21c",
            ),
            NoteRecord(
                noteId = "art-pen-topology",
                kind = NoteItemKind.ARTIFACT,
                title = "Pen Relay Topology Snapshot",
                body = "## Active Routes\n\n```text\nmac-studio  -> Direct LAN (4ms)\nlidge-build -> Pen Relay (28ms)\n```\n\n> Keep fallback timeouts bounded under 3s.",
                tags = listOf("network", "pen"),
                pinned = false,
                version = 2L,
                updatedAtMs = 1_766_000_300_000L,
                contentHash = "sha256:4b12d0e",
            ),
            NoteRecord(
                noteId = "note-voice-brief",
                kind = NoteItemKind.NOTE,
                title = "Design Review Notes — Recessed Precision",
                body = "- Flat opaque cards with 1pt hairline borders\n- Neutral ink primary controls\n- Semantic hue reserved strictly for warnings, danger, and status",
                tags = listOf("design", "ios"),
                pinned = false,
                version = 1L,
                updatedAtMs = 1_766_000_200_000L,
                contentHash = "sha256:77c10ab",
            ),
        )
    }
}

/** Uncommitted local draft editing a note from a specific [baseVersion]. */
data class NoteDraft(
    val noteId: String,
    val baseVersion: Long,
    val title: String,
    val body: String,
    val tags: List<String>,
    val updatedAtMs: Long,
    val dirty: Boolean,
) {
    val id: String get() = noteId
}

/** Detected conflict between a dirty local draft and a newer remote revision. */
data class NoteConflict(
    val noteId: String,
    val baseVersion: Long,
    val remoteVersion: Long,
    val localTitle: String,
    val localBody: String,
    val localTags: List<String>,
    val remoteTitle: String,
    val remoteBody: String,
    val remoteTags: List<String>,
) {
    val id: String get() = noteId
}

/** Deterministic catalog search & tag filter criteria. */
data class NoteFilter(
    val query: String = "",
    val requiredTags: List<String> = emptyList(),
    val kind: NoteItemKind? = null,
    val pinnedOnly: Boolean = false,
)

/** Outcome of resolving an active note conflict. */
data class NoteConflictOutcome(
    val noteId: String,
    val resolution: NoteConflictResolution,
    val updatedRecord: NoteRecord? = null,
    val createdCopy: NoteRecord? = null,
    val copyTitle: String? = null,
)

/** Typed error surface for M1-H2 Notes domain operations. */
sealed class NotesDomainError(
    override val message: String,
) : Exception(message) {
    val errorDescription: String get() = message

    data class RevisionConflict(
        val noteId: String,
        val expectedVersion: Long,
        val actualVersion: Long,
    ) : NotesDomainError(
        "Note \"$noteId\" changed remotely (expected v$expectedVersion, remote is v$actualVersion).",
    )

    data object EmptyTitle : NotesDomainError("Note title cannot be empty.")

    data class TitleTooLong(
        val actual: Int,
        val limit: Int,
    ) : NotesDomainError("Note title exceeds limit ($actual > $limit characters).")

    data class ContentTooLarge(
        val bytes: Int,
        val max: Int,
    ) : NotesDomainError("Note body exceeds limit ($bytes > $max bytes).")

    data class InvalidTag(
        val tag: String,
    ) : NotesDomainError(
        "Invalid note tag \"$tag\". Tags cannot be empty, exceed $MAX_TAG_CHARS chars, or contain spaces.",
    )

    data class NotFound(
        val noteId: String,
    ) : NotesDomainError("Note \"$noteId\" was not found.")

    data class ConflictNotActive(
        val noteId: String,
    ) : NotesDomainError("Note \"$noteId\" has no active conflict.")

    data object Offline : NotesDomainError("Host is offline. Reconnect to load or save notes.")
}

/** Pure validation & normalization helpers matching Rust `goat2-client-core::domains::notes::store`. */
object NotesValidation {
    fun validateTitleAndBody(title: String, body: String) {
        val trimmed = title.trim()
        if (trimmed.isEmpty()) {
            throw NotesDomainError.EmptyTitle
        }
        val charCount = trimmed.codePointCount(0, trimmed.length)
        if (charCount > MAX_NOTE_TITLE_CHARS) {
            throw NotesDomainError.TitleTooLong(actual = charCount, limit = MAX_NOTE_TITLE_CHARS)
        }
        val byteCount = body.toByteArray(Charsets.UTF_8).size
        if (byteCount > MAX_NOTE_BODY_BYTES) {
            throw NotesDomainError.ContentTooLarge(bytes = byteCount, max = MAX_NOTE_BODY_BYTES)
        }
    }

    fun validateAndNormalizeTags(tags: List<String>): List<String> {
        val unique = linkedSetOf<String>()
        for (raw in tags) {
            val trimmed = raw.trim().lowercase(Locale.ROOT)
            if (!isValidNormalizedTag(trimmed)) {
                throw NotesDomainError.InvalidTag(tag = raw)
            }
            unique.add(trimmed)
        }
        return unique.sorted()
    }

    fun normalizeTagsLossy(tags: List<String>): List<String> {
        val unique = linkedSetOf<String>()
        for (raw in tags) {
            val trimmed = raw.trim().lowercase(Locale.ROOT)
            if (isValidNormalizedTag(trimmed)) {
                unique.add(trimmed)
            }
        }
        return unique.sorted()
    }

    private fun isValidNormalizedTag(trimmed: String): Boolean {
        if (trimmed.isEmpty() || trimmed.codePointCount(0, trimmed.length) > MAX_TAG_CHARS) {
            return false
        }
        return trimmed.none { ch -> ch.isWhitespace() || ch.isISOControl() }
    }

    fun makeCopyTitle(original: String): String {
        val suffix = " (Copy)"
        val trimmed = original.trim()
        val maxBase = maxOf(0, MAX_NOTE_TITLE_CHARS - suffix.codePointCount(0, suffix.length))
        val totalCodePoints = trimmed.codePointCount(0, trimmed.length)
        val base = if (totalCodePoints <= maxBase) {
            trimmed
        } else {
            val endIndex = trimmed.offsetByCodePoints(0, maxBase)
            trimmed.substring(0, endIndex)
        }
        return "$base$suffix"
    }
}

/** Async transport contract for Notes catalog loading, optimistic-concurrency saves, and conflict resolution. */
interface NotesClient {
    suspend fun loadCatalog(): List<NoteRecord>

    suspend fun createNote(
        kind: NoteItemKind,
        title: String,
        body: String,
        tags: List<String>,
        nowMs: Long,
    ): NoteRecord

    suspend fun saveNote(
        noteId: String,
        expectedVersion: Long,
        title: String,
        body: String,
        tags: List<String>,
        nowMs: Long,
    ): NoteRecord

    suspend fun upsertRemoteNote(record: NoteRecord): NoteRecord

    /**
     * Records a locally detected remote divergence conflict without mutating or overwriting the
     * authoritative remote record. Implementations that do not track client-side conflicts may no-op.
     */
    suspend fun recordDetectedConflict(conflict: NoteConflict) {}

    suspend fun resolveConflict(
        noteId: String,
        strategy: NoteConflictResolution,
        localTitle: String,
        localBody: String,
        localTags: List<String>,
        nowMs: Long,
    ): NoteConflictOutcome

    suspend fun deleteNote(noteId: String)

    /**
     * Revision-guarded delete matching GOAT 1 `baseRevision` semantics.
     * Never silently degrades to unconditional deletion: default checks the current catalog
     * version and throws [NotesDomainError.RevisionConflict] on mismatch.
     */
    suspend fun deleteNote(noteId: String, expectedVersion: Long) {
        val current = loadCatalog().firstOrNull { it.noteId == noteId }
            ?: throw NotesDomainError.NotFound(noteId = noteId)
        if (current.version != expectedVersion) {
            throw NotesDomainError.RevisionConflict(
                noteId = noteId,
                expectedVersion = expectedVersion,
                actualVersion = current.version,
            )
        }
        deleteNote(noteId)
    }
}

/** Deterministic Mutex-guarded in-memory client implementing [NotesClient] with `expected_version` conflict detection. */
class PreviewNotesClient(
    records: List<NoteRecord> = NoteRecord.previewCatalog,
    isOffline: Boolean = false,
) : NotesClient {
    private val mutex = Mutex()
    private val recordsById = LinkedHashMap<String, NoteRecord>()
    private val conflictsById = LinkedHashMap<String, NoteConflict>()
    private var offline: Boolean = isOffline
    private var nextSequence: Long = 1L

    init {
        for (record in records) {
            val normalized = normalizedRecord(record)
            recordsById[normalized.noteId] = normalized
        }
    }

    suspend fun setOffline(offline: Boolean) {
        mutex.withLock {
            this.offline = offline
        }
    }

    suspend fun activeConflict(noteId: String): NoteConflict? = mutex.withLock {
        conflictsById[noteId]
    }

    override suspend fun loadCatalog(): List<NoteRecord> = mutex.withLock {
        if (offline) throw NotesDomainError.Offline
        recordsById.values.toList()
    }

    override suspend fun createNote(
        kind: NoteItemKind,
        title: String,
        body: String,
        tags: List<String>,
        nowMs: Long,
    ): NoteRecord = mutex.withLock {
        if (offline) throw NotesDomainError.Offline
        NotesValidation.validateTitleAndBody(title = title, body = body)
        val normalizedTags = NotesValidation.validateAndNormalizeTags(tags)
        val noteId = makeNextId(prefix = if (kind == NoteItemKind.ARTIFACT) "art" else "note")
        val record = NoteRecord(
            noteId = noteId,
            environmentId = "env-local",
            kind = kind,
            title = title.trim(),
            body = body,
            tags = normalizedTags,
            pinned = false,
            version = 1L,
            updatedAtMs = nowMs,
            contentHash = null,
        )
        recordsById[noteId] = record
        record
    }

    override suspend fun saveNote(
        noteId: String,
        expectedVersion: Long,
        title: String,
        body: String,
        tags: List<String>,
        nowMs: Long,
    ): NoteRecord = mutex.withLock {
        if (offline) throw NotesDomainError.Offline
        val existing = recordsById[noteId] ?: throw NotesDomainError.NotFound(noteId = noteId)
        if (existing.version != expectedVersion) {
            val conflict = NoteConflict(
                noteId = noteId,
                baseVersion = expectedVersion,
                remoteVersion = existing.version,
                localTitle = title,
                localBody = body,
                localTags = NotesValidation.normalizeTagsLossy(tags),
                remoteTitle = existing.title,
                remoteBody = existing.body,
                remoteTags = existing.tags,
            )
            conflictsById[noteId] = conflict
            throw NotesDomainError.RevisionConflict(
                noteId = noteId,
                expectedVersion = expectedVersion,
                actualVersion = existing.version,
            )
        }
        NotesValidation.validateTitleAndBody(title = title, body = body)
        val normalizedTags = NotesValidation.validateAndNormalizeTags(tags)
        val updated = existing.copy(
            title = title.trim(),
            body = body,
            tags = normalizedTags,
            version = existing.version + 1L,
            updatedAtMs = nowMs,
        )
        recordsById[noteId] = updated
        conflictsById.remove(noteId)
        updated
    }

    override suspend fun upsertRemoteNote(record: NoteRecord): NoteRecord = mutex.withLock {
        val normalized = normalizedRecord(record)
        val existing = recordsById[normalized.noteId]
        if (existing != null && normalized.version < existing.version) {
            return@withLock existing
        }
        recordsById[normalized.noteId] = normalized
        normalized
    }

    override suspend fun recordDetectedConflict(conflict: NoteConflict) {
        mutex.withLock {
            conflictsById[conflict.noteId] = conflict
        }
    }

    override suspend fun resolveConflict(
        noteId: String,
        strategy: NoteConflictResolution,
        localTitle: String,
        localBody: String,
        localTags: List<String>,
        nowMs: Long,
    ): NoteConflictOutcome = mutex.withLock {
        if (offline) throw NotesDomainError.Offline
        val conflict = conflictsById[noteId]
            ?: throw NotesDomainError.ConflictNotActive(noteId = noteId)
        val remote = recordsById[noteId] ?: run {
            conflictsById.remove(noteId)
            throw NotesDomainError.NotFound(noteId = noteId)
        }

        when (strategy) {
            NoteConflictResolution.KEEP_LOCAL -> {
                NotesValidation.validateTitleAndBody(title = localTitle, body = localBody)
                val normalizedTags = NotesValidation.validateAndNormalizeTags(localTags)
                val overwritten = remote.copy(
                    title = localTitle.trim(),
                    body = localBody,
                    tags = normalizedTags,
                    version = maxOf(remote.version, conflict.remoteVersion) + 1L,
                    updatedAtMs = nowMs,
                )
                recordsById[noteId] = overwritten
                conflictsById.remove(noteId)
                NoteConflictOutcome(
                    noteId = noteId,
                    resolution = NoteConflictResolution.KEEP_LOCAL,
                    updatedRecord = overwritten,
                    createdCopy = null,
                    copyTitle = null,
                )
            }

            NoteConflictResolution.KEEP_REMOTE -> {
                conflictsById.remove(noteId)
                NoteConflictOutcome(
                    noteId = noteId,
                    resolution = NoteConflictResolution.KEEP_REMOTE,
                    updatedRecord = remote,
                    createdCopy = null,
                    copyTitle = null,
                )
            }

            NoteConflictResolution.SAVE_AS_COPY -> {
                NotesValidation.validateTitleAndBody(title = localTitle, body = localBody)
                val normalizedTags = NotesValidation.validateAndNormalizeTags(localTags)
                val copyTitle = NotesValidation.makeCopyTitle(localTitle)
                val copyId = makeNextId(prefix = "$noteId-copy")
                val copyRecord = NoteRecord(
                    noteId = copyId,
                    environmentId = remote.environmentId,
                    kind = remote.kind,
                    title = copyTitle,
                    body = localBody,
                    tags = normalizedTags,
                    pinned = false,
                    version = 1L,
                    updatedAtMs = nowMs,
                    contentHash = null,
                )
                recordsById[copyId] = copyRecord
                conflictsById.remove(noteId)
                NoteConflictOutcome(
                    noteId = noteId,
                    resolution = NoteConflictResolution.SAVE_AS_COPY,
                    updatedRecord = remote,
                    createdCopy = copyRecord,
                    copyTitle = copyTitle,
                )
            }
        }
    }

    override suspend fun deleteNote(noteId: String) {
        mutex.withLock {
            if (offline) throw NotesDomainError.Offline
            if (recordsById.remove(noteId) == null) {
                throw NotesDomainError.NotFound(noteId = noteId)
            }
            conflictsById.remove(noteId)
        }
    }

    override suspend fun deleteNote(noteId: String, expectedVersion: Long) {
        mutex.withLock {
            if (offline) throw NotesDomainError.Offline
            val existing = recordsById[noteId] ?: throw NotesDomainError.NotFound(noteId = noteId)
            if (existing.version != expectedVersion) {
                throw NotesDomainError.RevisionConflict(
                    noteId = noteId,
                    expectedVersion = expectedVersion,
                    actualVersion = existing.version,
                )
            }
            recordsById.remove(noteId)
            conflictsById.remove(noteId)
        }
    }

    private fun makeNextId(prefix: String): String {
        val seq = nextSequence
        nextSequence += 1L
        val padded = seq.toString().padStart(4, '0')
        return "$prefix-$padded"
    }

    private companion object {
        fun normalizedRecord(record: NoteRecord): NoteRecord = record.copy(
            tags = NotesValidation.normalizeTagsLossy(record.tags),
        )
    }
}
