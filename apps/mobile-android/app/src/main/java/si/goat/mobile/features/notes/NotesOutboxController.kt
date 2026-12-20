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
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.NoteDocumentItem
import si.goat.mobile.core.NoteOutboxRow
import si.goat.mobile.core.NoteOutboxState
import si.goat.mobile.core.NoteSentEdit
import si.goat.mobile.core.NoteStatus
import si.goat.mobile.core.NoteWriteOutcome
import si.goat.mobile.core.NoteWriteRequest

interface NotesOutboxStorage {
    suspend fun load(): List<NoteOutboxRow>
    suspend fun save(row: NoteOutboxRow)
    suspend fun remove(row: NoteOutboxRow)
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
    val base: String?,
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

    private val flushingEnvs = mutableMapOf<String, Deferred<Unit>>()
    private val changedDuringFlush = mutableSetOf<String>()
    private val requestedDuringFlush = mutableMapOf<String, Int>()
    private val acknowledged = linkedMapOf<String, AcknowledgedSave>()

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

    private suspend fun replaceLocked(before: NoteOutboxRow, after: NoteOutboxRow?) {
        if (after != null) storage.save(after) else storage.remove(before)
        val key = noteOutboxKey(before.environmentId, before.path)
        val filtered = _rows.value.filterNot { noteOutboxKey(it.environmentId, it.path) == key }
        _rows.value = if (after != null) filtered + after else filtered
    }

    private fun findLocked(environmentId: String, path: String): NoteOutboxRow? {
        val key = noteOutboxKey(environmentId, path)
        return _rows.value.find { noteOutboxKey(it.environmentId, it.path) == key }
    }

    /** Enqueues an edit and returns the baseRevision the outbox will send it on. */
    suspend fun enqueue(edit: NoteEdit, continues: NoteSavedSnapshot? = null): String? {
        restore()
        return writeMutex.withLock {
            val key = noteOutboxKey(edit.environmentId, edit.path)
            val previous = acknowledged[key]
            val hasExistingRow = _rows.value.any { noteOutboxKey(it.environmentId, it.path) == key }
            val rebased = if (
                continues != null &&
                previous != null &&
                !hasExistingRow &&
                previous.base == edit.baseRevision &&
                previous.note.body == continues.body &&
                previous.note.status == continues.status
            ) {
                edit.copy(baseRevision = previous.note.revision)
            } else {
                edit
            }
            val merged = enqueueNote(_rows.value, rebased)
            val next = merged.first { noteOutboxKey(it.environmentId, it.path) == key }
            storage.save(next)
            acknowledged.remove(key)
            _rows.value = merged
            if (edit.environmentId in flushingEnvs) {
                changedDuringFlush.add(edit.environmentId)
            }
            next.baseRevision
        }
    }

    suspend fun discard(environmentId: String, path: String, version: Long): Boolean {
        restore()
        return writeMutex.withLock {
            val row = findLocked(environmentId, path) ?: return@withLock false
            if (row.inFlight != null || row.localUpdatedAt != version) return@withLock false
            replaceLocked(row, null)
            true
        }
    }

    suspend fun resolve(environmentId: String, path: String, choice: NoteConflictChoice) {
        restore()
        writeMutex.withLock {
            val row = findLocked(environmentId, path) ?: return@withLock
            replaceLocked(row, resolveNote(row, choice))
            if (choice == NoteConflictChoice.MINE && environmentId in flushingEnvs) {
                changedDuringFlush.add(environmentId)
            }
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
            var existing: Deferred<Unit>? = null
            coroutineScope {
                var ownedDeferred: Deferred<Unit>? = null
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
                waited.await()
                return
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

    private suspend fun runFlushLoop(
        environmentId: String,
        send: suspend (NoteWriteRequest) -> NoteDelivery,
        canSend: () -> Boolean,
    ) {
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
            if (!changed && !requested) break
            if (requested) replayedGenerations.add(generation!!)
        } while (canSend())
    }

    private suspend fun drainOnce(
        environmentId: String,
        send: suspend (NoteWriteRequest) -> NoteDelivery,
        canSend: () -> Boolean,
    ) {
        restore()
        _errors.value = _errors.value - environmentId
        writeMutex.withLock {
            val stale = _rows.value.filter { it.environmentId == environmentId && it.inFlight != null }
            for (row in stale) {
                replaceLocked(row, row.copy(inFlight = null))
            }
        }
        val attempted = mutableSetOf<String>()
        while (canSend()) {
            val sent = writeMutex.withLock {
                val candidate = _rows.value.firstOrNull {
                    it.environmentId == environmentId &&
                        it.state == NoteOutboxState.PENDING &&
                        it.inFlight == null &&
                        it.path !in attempted
                } ?: return@withLock null
                val marked = markNoteInFlight(candidate)
                replaceLocked(candidate, marked)
                marked
            }
            if (sent == null || !canSend()) {
                if (sent != null) {
                    writeMutex.withLock {
                        val row = findLocked(environmentId, sent.path)
                        if (row != null) replaceLocked(row, row.copy(inFlight = null))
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
                        if (row != null) runCatching { replaceLocked(row, row.copy(inFlight = null)) }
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
                            acknowledgeNote(row, sentEdit.localUpdatedAt, delivery.note.revision)
                        } else {
                            row
                        }
                        if (next == null && sentEdit != null) {
                            val key = noteOutboxKey(row.environmentId, row.path)
                            acknowledged.remove(key)
                            acknowledged[key] = AcknowledgedSave(sentEdit.baseRevision, delivery.note)
                            while (acknowledged.size > ACKNOWLEDGED_LIMIT) {
                                val oldest = acknowledged.keys.first()
                                acknowledged.remove(oldest)
                            }
                        }
                        replaceLocked(row, next)
                    }
                    is NoteDelivery.Conflict -> replaceLocked(row, conflictNote(row, delivery.current))
                    is NoteDelivery.Retry -> {
                        _errors.value = _errors.value + (environmentId to delivery.message)
                        replaceLocked(row, row.copy(inFlight = null))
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

    fun controllerFor(coreClient: GoatCoreClient): NotesOutboxController = synchronized(lock) {
        controllers.getOrPut(coreClient) {
            NotesOutboxController(
                storage = object : NotesOutboxStorage {
                    override suspend fun load(): List<NoteOutboxRow> =
                        when (val result = coreClient.loadNoteOutbox()) {
                            is CoreValueResult.Success -> result.value
                            is CoreValueResult.Failure -> throw IllegalStateException(result.message)
                        }

                    override suspend fun save(row: NoteOutboxRow) {
                        val result = coreClient.saveNoteOutboxRow(row)
                        if (result is CoreValueResult.Failure) throw IllegalStateException(result.message)
                    }

                    override suspend fun remove(row: NoteOutboxRow) {
                        val result = coreClient.removeNoteOutboxRow(row.environmentId, row.path)
                        if (result is CoreValueResult.Failure) throw IllegalStateException(result.message)
                    }
                },
            )
        }
    }
}

/** Flushes queued edits for [environmentId] through [coreClient] when write access and connection permit. */
suspend fun flushNotesOutbox(
    coreClient: GoatCoreClient,
    environmentId: String,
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
    )
}
