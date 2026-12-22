package si.goat.mobile.features.notes

import java.text.Normalizer
import java.util.WeakHashMap
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient

interface NotesOutboxStorage {
    suspend fun load(): List<NoteOutboxRow>
    suspend fun save(row: NoteOutboxRow)
    suspend fun remove(row: NoteOutboxRow)

    suspend fun enqueue(existingRows: List<NoteOutboxRow>, edit: NoteEdit): NoteOutboxRow {
        val merged = enqueueNote(existingRows, edit)
        val canonical = validateNotePath(edit.path)
            ?: throw IllegalArgumentException("Invalid note path: ${edit.path}")
        val key = noteOutboxKey(edit.environmentId, canonical)
        val next = merged.first { noteOutboxKey(it.environmentId, it.path) == key }
        save(next)
        return next
    }

    suspend fun markInFlight(row: NoteOutboxRow): NoteOutboxRow {
        val marked = markNoteInFlight(row)
        save(marked)
        return marked
    }

    suspend fun ack(row: NoteOutboxRow, sentVersion: Long, revision: String): NoteOutboxRow? {
        val next = acknowledgeNote(row, sentVersion, revision)
        if (next != null) save(next) else remove(row)
        return next
    }

    suspend fun markConflict(row: NoteOutboxRow, current: NoteDocumentItem): NoteOutboxRow {
        val conflicted = conflictNote(row, current)
        save(conflicted)
        return conflicted
    }

    suspend fun resolveConflict(row: NoteOutboxRow, choice: NoteConflictChoice): NoteOutboxRow? {
        val next = resolveNote(row, choice)
        if (next != null) save(next) else remove(row)
        return next
    }

    suspend fun clearInFlight(row: NoteOutboxRow): NoteOutboxRow? {
        val cleared = row.copy(inFlight = null)
        save(cleared)
        return cleared
    }

    suspend fun revokeEnvironment(
        environmentId: String,
        reason: NoteRevocationReason,
        nowMs: Long,
    ): NoteRevokedEnvironmentTombstone = throw UnsupportedOperationException("Environment revocation requires NotesStoreHandle")

    suspend fun reinstateEnvironment(environmentId: String): NoteRevokedEnvironmentTombstone? = null

    suspend fun isEnvironmentRevoked(environmentId: String): Boolean = false
}

data class NoteEdit(
    val environmentId: String,
    val path: String,
    val body: String,
    val status: NoteStatus?,
    val baseRevision: String?,
    val localUpdatedAt: Long,
)

data class NoteSavedSnapshot(
    val body: String,
    val status: NoteStatus?,
)

sealed interface NoteDelivery {
    data class Saved(val note: NoteDocumentItem) : NoteDelivery
    data class Conflict(val current: NoteDocumentItem) : NoteDelivery
    data class Retry(val message: NotesText) : NoteDelivery
}

enum class NoteConflictChoice {
    MINE,
    THEIRS,
}

private const val ACKNOWLEDGED_LIMIT = 8

fun noteOutboxKey(environmentId: String, path: String): String =
    "$environmentId\u0000${Normalizer.normalize(path, Normalizer.Form.NFC)}"

/** Exact port of `packages/goat2-client/runtime/notes/outbox.ts` `enqueueNote`. */
fun enqueueNote(rows: List<NoteOutboxRow>, edit: NoteEdit): List<NoteOutboxRow> {
    val canonical = validateNotePath(edit.path)
        ?: throw IllegalArgumentException("Invalid note path: ${edit.path}")
    val key = noteOutboxKey(edit.environmentId, canonical)
    val previous = rows.find { noteOutboxKey(it.environmentId, it.path) == key }
    val next = NoteOutboxRow(
        environmentId = edit.environmentId,
        path = canonical,
        body = edit.body,
        status = edit.status ?: previous?.status,
        baseRevision = if (previous != null) previous.baseRevision else edit.baseRevision,
        localUpdatedAt = maxOf(edit.localUpdatedAt, (previous?.localUpdatedAt ?: -1L) + 1L),
        state = previous?.state ?: NoteOutboxState.PENDING,
        current = previous?.current,
        inFlight = previous?.inFlight,
    )
    return rows.filterNot { noteOutboxKey(it.environmentId, it.path) == key } + next
}

fun markNoteInFlight(row: NoteOutboxRow): NoteOutboxRow {
    if (row.state == NoteOutboxState.CONFLICT || row.inFlight != null) return row
    return row.copy(
        inFlight = NoteSentEdit(
            body = row.body,
            status = row.status,
            baseRevision = row.baseRevision,
            localUpdatedAt = row.localUpdatedAt,
        ),
    )
}

/** An older response must neither erase a newer edit nor acknowledge a different send. */
fun acknowledgeNote(row: NoteOutboxRow, sentVersion: Long, revision: String): NoteOutboxRow? {
    if (row.inFlight?.localUpdatedAt != sentVersion) return row
    if (row.localUpdatedAt == sentVersion) return null
    return row.copy(baseRevision = revision, inFlight = null)
}

fun conflictNote(row: NoteOutboxRow, current: NoteDocumentItem): NoteOutboxRow =
    row.copy(state = NoteOutboxState.CONFLICT, current = current, inFlight = null)

fun resolveNote(row: NoteOutboxRow, choice: NoteConflictChoice): NoteOutboxRow? {
    if (row.state != NoteOutboxState.CONFLICT || row.current == null) return row
    return when (choice) {
        NoteConflictChoice.THEIRS -> null
        NoteConflictChoice.MINE -> row.copy(
            baseRevision = row.current.revision,
            state = NoteOutboxState.PENDING,
            current = null,
            inFlight = null,
        )
    }
}

/** A process cannot resume an in-memory request; replay uses optimistic concurrency. */
fun restoreNote(row: NoteOutboxRow): NoteOutboxRow = row.copy(inFlight = null)

fun noteWriteInput(row: NoteOutboxRow): NoteWriteRequest {
    val edit = row.inFlight
    return if (edit != null) {
        NoteWriteRequest(row.path, edit.body, edit.status, edit.baseRevision)
    } else {
        NoteWriteRequest(row.path, row.body, row.status, row.baseRevision)
    }
}

fun notesErrorMessage(error: Throwable?): NotesText =
    error?.message?.takeIf { it.isNotBlank() }?.let(NotesText::Raw)
        ?: NotesText.Res(R.string.a8_notes_err_could_not_load)

/** Exact port of `apps/mobile/src/features/notes/rpc/delivery.ts` `deliverNoteWrite`. */
suspend fun deliverNoteWrite(
    input: NoteWriteRequest,
    write: suspend (NoteWriteRequest) -> Result<NoteWriteOutcome>,
    read: suspend (String) -> Result<NoteDocumentItem>,
): NoteDelivery {
    val writeResult = write(input)
    val outcome = writeResult.getOrElse { err ->
        return NoteDelivery.Retry(notesErrorMessage(err))
    }
    return when (outcome) {
        is NoteWriteOutcome.Saved -> NoteDelivery.Saved(outcome.note)
        is NoteWriteOutcome.Conflict -> NoteDelivery.Conflict(outcome.current)
        NoteWriteOutcome.Exists -> {
            val readResult = read(input.path)
            readResult.fold(
                onSuccess = { NoteDelivery.Conflict(it) },
                onFailure = { NoteDelivery.Retry(notesErrorMessage(it)) },
            )
        }
    }
}

private data class AcknowledgedSave(
    /** Every revision an editor may still hold for this text: earlier saves of one flush rebase the later ones. */
    val bases: Set<String?>,
    val note: NoteDocumentItem,
)

/**
 * Coroutine port of `apps/mobile/src/features/notes/outbox-controller.ts`.
 * Serializes storage writes while allowing edits to persist while a network write is in flight.
 */
class NotesOutboxController(
    private val storage: NotesOutboxStorage,
) {
    private val writeMutex = Mutex()
    private val restoreMutex = Mutex()
    private val flushMutex = Mutex()

    private var restored = false
    private val _rows = MutableStateFlow<List<NoteOutboxRow>>(emptyList())
    val rows: StateFlow<List<NoteOutboxRow>> = _rows.asStateFlow()

    private val _errors = MutableStateFlow<Map<String, NotesText>>(emptyMap())
    val errors: StateFlow<Map<String, NotesText>> = _errors.asStateFlow()

    private val flushingEnvs = mutableMapOf<String, Deferred<Boolean>>()
    private val changedDuringFlush = mutableSetOf<String>()
    private val requestedDuringFlush = mutableMapOf<String, Int>()
    private val acknowledged = linkedMapOf<String, AcknowledgedSave>()
    private val rebasedFrom = mutableMapOf<String, Set<String?>>()

    fun getSnapshot(): List<NoteOutboxRow> = _rows.value

    fun error(environmentId: String): NotesText? = _errors.value[environmentId]

    suspend fun restore() {
        restoreMutex.withLock {
            if (restored) return
            val loaded = storage.load().map(::restoreNote)
            writeMutex.withLock {
                _rows.value = loaded
                restored = true
            }
        }
    }

    private fun applyRowUpdateLocked(environmentId: String, path: String, after: NoteOutboxRow?) {
        val key = noteOutboxKey(environmentId, path)
        val filtered = _rows.value.filterNot { noteOutboxKey(it.environmentId, it.path) == key }
        _rows.value = if (after != null) filtered + after else filtered
    }

    private fun findLocked(environmentId: String, path: String): NoteOutboxRow? {
        val key = noteOutboxKey(environmentId, path)
        return _rows.value.find { noteOutboxKey(it.environmentId, it.path) == key }
    }

    /** Enqueues an edit through Rust `NotesStoreHandle` and returns the baseRevision the outbox will send it on. */
    suspend fun enqueue(edit: NoteEdit, continues: NoteSavedSnapshot? = null): String? {
        restore()
        return writeMutex.withLock {
            val canonical = validateNotePath(edit.path)
                ?: throw IllegalArgumentException("Invalid note path: ${edit.path}")
            val canonicalEdit = edit.copy(path = canonical)
            val key = noteOutboxKey(canonicalEdit.environmentId, canonical)
            val previous = acknowledged[key]
            val hasExistingRow = _rows.value.any { noteOutboxKey(it.environmentId, it.path) == key }
            val rebased = if (
                continues != null &&
                previous != null &&
                !hasExistingRow &&
                canonicalEdit.baseRevision in previous.bases &&
                previous.note.body == continues.body &&
                previous.note.status == continues.status
            ) {
                canonicalEdit.copy(baseRevision = previous.note.revision)
            } else {
                canonicalEdit
            }
            val next = storage.enqueue(_rows.value, rebased)
            acknowledged.remove(key)
            applyRowUpdateLocked(canonicalEdit.environmentId, canonical, next)
            if (canonicalEdit.environmentId in flushingEnvs) {
                changedDuringFlush.add(canonicalEdit.environmentId)
            }
            next.baseRevision
        }
    }

    suspend fun discard(environmentId: String, path: String, version: Long): Boolean {
        restore()
        return writeMutex.withLock {
            val row = findLocked(environmentId, path) ?: return@withLock false
            if (row.inFlight != null || row.localUpdatedAt != version) return@withLock false
            storage.remove(row)
            applyRowUpdateLocked(row.environmentId, row.path, null)
            rebasedFrom.remove(noteOutboxKey(row.environmentId, row.path))
            true
        }
    }

    suspend fun resolve(environmentId: String, path: String, choice: NoteConflictChoice) {
        restore()
        writeMutex.withLock {
            val row = findLocked(environmentId, path) ?: return@withLock
            if (row.state != NoteOutboxState.CONFLICT) return@withLock
            if (choice == NoteConflictChoice.MINE && row.current == null) return@withLock
            val next = storage.resolveConflict(row, choice)
            applyRowUpdateLocked(row.environmentId, row.path, next)
            rebasedFrom.remove(noteOutboxKey(row.environmentId, row.path))
            if (choice == NoteConflictChoice.MINE && environmentId in flushingEnvs) {
                changedDuringFlush.add(environmentId)
            }
        }
    }

    suspend fun revokeEnvironment(
        environmentId: String,
        reason: NoteRevocationReason,
        nowMs: Long = System.currentTimeMillis(),
    ): NoteRevokedEnvironmentTombstone {
        restore()
        return writeMutex.withLock {
            val tombstone = storage.revokeEnvironment(environmentId, reason, nowMs)
            _rows.value = _rows.value.filterNot { it.environmentId == environmentId }
            acknowledged.keys.removeAll { it.startsWith("$environmentId\u0000") }
            rebasedFrom.keys.removeAll { it.startsWith("$environmentId\u0000") }
            _errors.value = _errors.value - environmentId
            tombstone
        }
    }

    suspend fun reinstateEnvironment(environmentId: String): NoteRevokedEnvironmentTombstone? {
        restore()
        return writeMutex.withLock {
            storage.reinstateEnvironment(environmentId)
        }
    }

    suspend fun isEnvironmentRevoked(environmentId: String): Boolean {
        restore()
        return writeMutex.withLock {
            storage.isEnvironmentRevoked(environmentId)
        }
    }

    suspend fun flush(
        environmentId: String,
        send: suspend (NoteWriteRequest) -> NoteDelivery,
        canSend: () -> Boolean,
        connectionGeneration: Int = 0,
    ) {
        while (true) {
            currentCoroutineContext().ensureActive()
            var existing: Deferred<Boolean>? = null
            coroutineScope {
                var ownedDeferred: Deferred<Boolean>? = null
                flushMutex.withLock {
                    val running = flushingEnvs[environmentId]
                    if (running != null && running.isActive) {
                        requestedDuringFlush[environmentId] = maxOf(
                            connectionGeneration,
                            requestedDuringFlush[environmentId] ?: 0,
                        )
                        existing = running
                    } else {
                        if (running != null) {
                            flushingEnvs.remove(environmentId)
                            requestedDuringFlush.remove(environmentId)
                        }
                        val created = async(start = CoroutineStart.LAZY) {
                            runFlushLoop(environmentId, send, canSend)
                        }
                        flushingEnvs[environmentId] = created
                        ownedDeferred = created
                    }
                }
                val activeOwned = ownedDeferred
                if (activeOwned != null) {
                    try {
                        activeOwned.start()
                        activeOwned.await()
                    } finally {
                        withContext(NonCancellable) {
                            flushMutex.withLock {
                                if (flushingEnvs[environmentId] === activeOwned) {
                                    flushingEnvs.remove(environmentId)
                                    requestedDuringFlush.remove(environmentId)
                                }
                            }
                        }
                    }
                }
            }
            val waited = existing ?: return
            try {
                // A flush whose owner may no longer send leaves this caller's pass undone; run it here then.
                if (waited.await() || !canSend()) return
            } catch (ce: CancellationException) {
                if (!currentCoroutineContext().isActive) throw ce
                // The prior flusher's scope cancelled while this caller is still active: clean up and retry.
                withContext(NonCancellable) {
                    flushMutex.withLock {
                        if (flushingEnvs[environmentId] === waited) {
                            flushingEnvs.remove(environmentId)
                            requestedDuringFlush.remove(environmentId)
                        }
                    }
                }
            }
        }
    }

    /** Returns false when a joined caller asked for another pass that [canSend] no longer allowed. */
    private suspend fun runFlushLoop(
        environmentId: String,
        send: suspend (NoteWriteRequest) -> NoteDelivery,
        canSend: () -> Boolean,
    ): Boolean {
        val replayedGenerations = mutableSetOf<Int>()
        do {
            writeMutex.withLock {
                changedDuringFlush.remove(environmentId)
            }
            flushMutex.withLock {
                requestedDuringFlush.remove(environmentId)
            }
            drainOnce(environmentId, send, canSend)
            val generation = flushMutex.withLock { requestedDuringFlush[environmentId] }
            val requested = generation != null && generation !in replayedGenerations
            val changed = writeMutex.withLock { environmentId in changedDuringFlush }
            if (!changed && !requested) return true
            if (requested) replayedGenerations.add(generation!!)
        } while (canSend())
        return false
    }

    private suspend fun drainOnce(
        environmentId: String,
        send: suspend (NoteWriteRequest) -> NoteDelivery,
        canSend: () -> Boolean,
    ) {
        restore()
        if (writeMutex.withLock { storage.isEnvironmentRevoked(environmentId) }) return
        _errors.value = _errors.value - environmentId
        writeMutex.withLock {
            val stale = _rows.value.filter { it.environmentId == environmentId && it.inFlight != null }
            for (row in stale) {
                val cleared = storage.clearInFlight(row)
                applyRowUpdateLocked(row.environmentId, row.path, cleared)
            }
        }
        val attempted = mutableSetOf<String>()
        while (canSend()) {
            val sent = writeMutex.withLock {
                if (storage.isEnvironmentRevoked(environmentId)) return@withLock null
                val candidate = _rows.value.firstOrNull {
                    it.environmentId == environmentId &&
                        it.state == NoteOutboxState.PENDING &&
                        it.inFlight == null &&
                        it.path !in attempted
                } ?: return@withLock null
                val marked = storage.markInFlight(candidate)
                applyRowUpdateLocked(candidate.environmentId, candidate.path, marked)
                marked
            }
            if (sent == null || !canSend()) {
                if (sent != null) {
                    writeMutex.withLock {
                        val row = findLocked(environmentId, sent.path)
                        if (row != null) {
                            val cleared = storage.clearInFlight(row)
                            applyRowUpdateLocked(row.environmentId, row.path, cleared)
                        }
                    }
                }
                break
            }
            val delivery = try {
                send(noteWriteInput(sent))
            } catch (ce: CancellationException) {
                withContext(NonCancellable) {
                    writeMutex.withLock {
                        val row = findLocked(environmentId, sent.path)
                        if (row != null) {
                            runCatching {
                                val cleared = storage.clearInFlight(row)
                                applyRowUpdateLocked(row.environmentId, row.path, cleared)
                            }
                        }
                    }
                }
                throw ce
            } catch (err: Throwable) {
                NoteDelivery.Retry(
                    err.message?.takeIf { it.isNotBlank() }?.let(NotesText::Raw)
                        ?: NotesText.Res(R.string.a8_notes_err_could_not_sync),
                )
            }
            writeMutex.withLock {
                val row = findLocked(environmentId, sent.path) ?: return@withLock
                val sentEdit = sent.inFlight
                when (delivery) {
                    is NoteDelivery.Saved -> {
                        val next = if (sentEdit != null) {
                            storage.ack(row, sentEdit.localUpdatedAt, delivery.note.revision)
                        } else {
                            row
                        }
                        val key = noteOutboxKey(row.environmentId, row.path)
                        if (next != null && sentEdit != null) {
                            rebasedFrom[key] = rebasedFrom[key].orEmpty() + sentEdit.baseRevision
                        }
                        if (next == null && sentEdit != null) {
                            val bases = rebasedFrom.remove(key).orEmpty() + sentEdit.baseRevision
                            acknowledged.remove(key)
                            acknowledged[key] = AcknowledgedSave(bases, delivery.note)
                            while (acknowledged.size > ACKNOWLEDGED_LIMIT) {
                                val oldest = acknowledged.keys.first()
                                acknowledged.remove(oldest)
                            }
                        }
                        applyRowUpdateLocked(row.environmentId, row.path, next)
                    }
                    is NoteDelivery.Conflict -> {
                        val conflicted = storage.markConflict(row, delivery.current)
                        applyRowUpdateLocked(row.environmentId, row.path, conflicted)
                        rebasedFrom.remove(noteOutboxKey(row.environmentId, row.path))
                    }
                    is NoteDelivery.Retry -> {
                        _errors.value = _errors.value + (environmentId to delivery.message)
                        val cleared = storage.clearInFlight(row)
                        applyRowUpdateLocked(row.environmentId, row.path, cleared)
                    }
                }
            }
            if (delivery !is NoteDelivery.Saved) attempted.add(sent.path)
        }
    }
}

/**
 * Shares one [NotesOutboxController] per [GoatCoreClient] instance across Notes, Note, and
 * NoteConflict screens while keeping test clients completely isolated.
 */
object NotesOutboxRegistry {
    private val lock = Any()
    private val controllers = WeakHashMap<GoatCoreClient, NotesOutboxController>()

    private fun <T> unwrapResult(result: CoreValueResult<T>): T = when (result) {
        is CoreValueResult.Success -> result.value
        is CoreValueResult.Failure -> throw IllegalStateException(result.message)
    }

    fun controllerFor(coreClient: GoatCoreClient): NotesOutboxController = synchronized(lock) {
        controllers.getOrPut(coreClient) {
            NotesOutboxController(
                storage = object : NotesOutboxStorage {
                    override suspend fun load(): List<NoteOutboxRow> =
                        unwrapResult(coreClient.listNoteOutboxRows(null))

                    override suspend fun save(row: NoteOutboxRow) {
                        unwrapResult(coreClient.saveNoteOutboxRow(row))
                    }

                    override suspend fun remove(row: NoteOutboxRow) {
                        unwrapResult(coreClient.removeNoteOutboxRow(row.environmentId, row.path))
                    }

                    override suspend fun enqueue(
                        existingRows: List<NoteOutboxRow>,
                        edit: NoteEdit,
                    ): NoteOutboxRow = unwrapResult(
                        coreClient.enqueueNoteOutboxRow(
                            environmentId = edit.environmentId,
                            path = edit.path,
                            body = edit.body,
                            status = edit.status,
                            baseRevision = edit.baseRevision,
                            nowMs = edit.localUpdatedAt,
                        ),
                    )

                    override suspend fun markInFlight(row: NoteOutboxRow): NoteOutboxRow =
                        unwrapResult(coreClient.markNoteOutboxInFlight(row.environmentId, row.path))

                    override suspend fun ack(
                        row: NoteOutboxRow,
                        sentVersion: Long,
                        revision: String,
                    ): NoteOutboxRow? = unwrapResult(
                        coreClient.ackNoteOutboxRow(row.environmentId, row.path, sentVersion, revision),
                    )

                    override suspend fun markConflict(
                        row: NoteOutboxRow,
                        current: NoteDocumentItem,
                    ): NoteOutboxRow = unwrapResult(
                        coreClient.markNoteOutboxConflict(row.environmentId, row.path, current),
                    )

                    override suspend fun resolveConflict(
                        row: NoteOutboxRow,
                        choice: NoteConflictChoice,
                    ): NoteOutboxRow? = unwrapResult(
                        coreClient.resolveNoteOutboxConflict(
                            environmentId = row.environmentId,
                            path = row.path,
                            keepMine = choice == NoteConflictChoice.MINE,
                            newBaseRevision = if (choice == NoteConflictChoice.MINE) row.current?.revision else null,
                        ),
                    )

                    override suspend fun clearInFlight(row: NoteOutboxRow): NoteOutboxRow? =
                        unwrapResult(coreClient.clearNoteOutboxInFlight(row.environmentId, row.path))

                    override suspend fun revokeEnvironment(
                        environmentId: String,
                        reason: NoteRevocationReason,
                        nowMs: Long,
                    ): NoteRevokedEnvironmentTombstone = unwrapResult(
                        coreClient.revokeNotesEnvironment(environmentId, reason, nowMs),
                    )

                    override suspend fun reinstateEnvironment(
                        environmentId: String,
                    ): NoteRevokedEnvironmentTombstone? = unwrapResult(
                        coreClient.reinstateNotesEnvironment(environmentId),
                    )

                    override suspend fun isEnvironmentRevoked(environmentId: String): Boolean =
                        unwrapResult(coreClient.isNotesEnvironmentRevoked(environmentId))
                },
            )
        }
    }
}

/**
 * Flushes queued edits for [environmentId] through [coreClient] when write access and connection permit.
 * A caller that joins a running flush gets one more pass per [connectionGeneration].
 */
suspend fun flushNotesOutbox(
    coreClient: GoatCoreClient,
    environmentId: String,
    connectionGeneration: Int = 0,
    canSend: () -> Boolean,
) {
    val controller = NotesOutboxRegistry.controllerFor(coreClient)
    controller.flush(
        environmentId = environmentId,
        send = { input ->
            deliverNoteWrite(
                input = input,
                write = { req ->
                    when (val res = coreClient.writeNote(environmentId, req)) {
                        is CoreValueResult.Success -> Result.success(res.value)
                        is CoreValueResult.Failure -> Result.failure(IllegalStateException(res.message))
                    }
                },
                read = { path ->
                    when (val res = coreClient.readNote(environmentId, path)) {
                        is CoreValueResult.Success -> Result.success(res.value)
                        is CoreValueResult.Failure -> Result.failure(IllegalStateException(res.message))
                    }
                },
            )
        },
        canSend = canSend,
        connectionGeneration = connectionGeneration,
    )
}
