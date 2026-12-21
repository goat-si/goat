package si.goat.mobile.features.notes

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import si.goat.mobile.core.ffi.DirectNotesOutboxUniFfi
import si.goat.mobile.core.ffi.RustNotesStoreBackend
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.devtools.CoreValueResult

/**
 * Durable RS-2 Rust `NotesStoreHandle` bridge (`openWithShellCache`, `note_outbox`, `revoked_envs`)
 * used by [LiveNotesHostCalls] with zero manual Kotlin disk files and zero JVM reflection.
 * All synchronous SQLite FFI operations run off the main thread on [ioDispatcher].
 */
internal class LiveNotesOutboxBridge(
    private val runtime: LiveGoatCoreClientRuntime,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
) {
    private sealed interface RustHandleResolution {
        data class Ready(val backend: RustNotesStoreBackend) : RustHandleResolution
        data object Unavailable : RustHandleResolution
        data class OpenFailed(val message: String) : RustHandleResolution
    }

    private val storeLock = Any()
    private var rustBackend: RustNotesStoreBackend? = null
    private var rustHandleResolved = false
    private var rustOpenedFromShellCache = false
    private var rustShellOpenHook: (() -> RustNotesStoreBackend)? = null
    private var rustShellReopenHook: (() -> RustNotesStoreBackend)? = null
    private val inFlightSnapshots = mutableMapOf<Pair<String, String>, NoteSentEdit>()
    private val fallbackEntries = LinkedHashMap<Pair<String, String>, NoteOutboxRow>()
    private val fallbackRevoked = LinkedHashMap<String, NoteRevokedEnvironmentTombstone>()

    fun attachForTest(
        backend: RustNotesStoreBackend?,
        onShellOpen: (() -> RustNotesStoreBackend)? = null,
        onShellReopen: (() -> RustNotesStoreBackend)? = null,
    ) = synchronized(storeLock) {
        rustBackend = backend
        rustHandleResolved = backend != null
        rustOpenedFromShellCache = onShellOpen != null || onShellReopen != null
        rustShellOpenHook = onShellOpen
        rustShellReopenHook = onShellReopen
        inFlightSnapshots.clear()
    }

    private inline fun <T> withRustNotesBackendLocked(
        fallbackMessage: String,
        block: (RustNotesStoreBackend) -> T,
    ): CoreValueResult<T>? = when (val resolved = resolveRustBackendLocked()) {
        RustHandleResolution.Unavailable -> null
        is RustHandleResolution.OpenFailed -> CoreValueResult.Failure(resolved.message, isUnavailable = false)
        is RustHandleResolution.Ready -> runCatching {
            CoreValueResult.Success(block(resolved.backend))
        }.getOrElse { err ->
            CoreValueResult.Failure(err.message ?: fallbackMessage, isUnavailable = false)
        }
    }

    private suspend inline fun <T> onIoLocked(crossinline block: () -> T): T =
        withContext(ioDispatcher) { synchronized(storeLock) { block() } }

    private fun overlayInFlightSnapshotLocked(row: NoteOutboxRow): NoteOutboxRow {
        if (row.inFlight == null) return row
        val snap = inFlightSnapshots[row.environmentId to row.path] ?: return row
        return row.copy(inFlight = snap)
    }

    suspend fun listRows(environmentId: String?): CoreValueResult<List<NoteOutboxRow>> = onIoLocked {
        withRustNotesBackendLocked("Failed to list Rust note outbox.") { backend ->
            backend.listNoteOutbox(environmentId).map(::overlayInFlightSnapshotLocked)
        } ?: CoreValueResult.Success(
            fallbackEntries.values
                .filter { environmentId == null || it.environmentId == environmentId }
                .sortedWith(compareBy({ it.localUpdatedAt }, { it.environmentId }, { it.path })),
        )
    }

    suspend fun enqueueRowOrNull(
        environmentId: String,
        path: String,
        body: String,
        status: NoteStatus?,
        baseRevision: String?,
        nowMs: Long,
        title: String?,
        tags: List<String>,
    ): CoreValueResult<NoteOutboxRow>? = onIoLocked {
        withRustNotesBackendLocked("Failed to enqueue note outbox.") { backend ->
            overlayInFlightSnapshotLocked(
                backend.enqueueNoteOutbox(
                    environmentId = environmentId,
                    path = path,
                    title = title,
                    body = body,
                    status = status,
                    tags = tags,
                    baseRevision = baseRevision,
                    nowMs = nowMs,
                ),
            )
        }
    }

    suspend fun markInFlightOrNull(environmentId: String, path: String): CoreValueResult<NoteOutboxRow>? =
        onIoLocked {
            withRustNotesBackendLocked("Failed to mark note outbox in-flight.") { backend ->
                val row = backend.markNoteOutboxInFlight(environmentId, path)
                val snapshot = NoteSentEdit(row.body, row.status, row.baseRevision, row.localUpdatedAt)
                inFlightSnapshots[environmentId to path] = snapshot
                row.copy(inFlight = snapshot)
            }
        }

    suspend fun ackRowOrNull(
        environmentId: String,
        path: String,
        sentUpdatedAtMs: Long,
        newRevision: String,
    ): CoreValueResult<NoteOutboxRow?>? = onIoLocked {
        withRustNotesBackendLocked("Failed to acknowledge note outbox.") { backend ->
            val mapped = backend.ackNoteOutbox(environmentId, path, sentUpdatedAtMs, newRevision)
                ?.let(::overlayInFlightSnapshotLocked)
            if (mapped == null || mapped.inFlight == null) {
                inFlightSnapshots.remove(environmentId to path)
            }
            mapped
        }
    }

    suspend fun markConflictOrNull(
        environmentId: String,
        path: String,
        current: NoteDocumentItem,
    ): CoreValueResult<NoteOutboxRow>? = onIoLocked {
        withRustNotesBackendLocked("Failed to mark note conflict.") { backend ->
            val remoteJson = LiveNotesWireCodec.serializeNoteDocument(current)
            val row = backend.markNoteOutboxConflict(environmentId, path, remoteJson)
            inFlightSnapshots.remove(environmentId to path)
            row.copy(current = current, inFlight = null)
        }
    }

    suspend fun resolveConflictOrNull(
        environmentId: String,
        path: String,
        keepMine: Boolean,
        newBaseRevision: String?,
    ): CoreValueResult<NoteOutboxRow?>? = onIoLocked {
        withRustNotesBackendLocked("Failed to resolve note conflict.") { backend ->
            val resolved = backend.resolveNoteOutboxConflict(environmentId, path, keepMine, newBaseRevision)
            inFlightSnapshots.remove(environmentId to path)
            resolved?.let(::overlayInFlightSnapshotLocked)
        }
    }

    suspend fun clearInFlightOrNull(environmentId: String, path: String): CoreValueResult<NoteOutboxRow?>? =
        onIoLocked {
            withRustNotesBackendLocked("Failed to clear in-flight note outbox.") { backend ->
                val refreshed = clearInFlightOnBackendLocked(backend, environmentId, path)
                refreshed.listNoteOutbox(environmentId)
                    .firstOrNull { it.environmentId == environmentId && it.path == path }
                    ?.let(::overlayInFlightSnapshotLocked)
            }
        }

    suspend fun saveRow(row: NoteOutboxRow): CoreValueResult<Unit> = onIoLocked {
        withRustNotesBackendLocked("Failed to persist note outbox row.") { backend ->
            val existing = backend.listNoteOutbox(row.environmentId)
                .firstOrNull { it.environmentId == row.environmentId && it.path == row.path }
                ?.let(::overlayInFlightSnapshotLocked)
            when {
                existing?.state == NoteOutboxState.CONFLICT && row.state == NoteOutboxState.PENDING -> {
                    backend.resolveNoteOutboxConflict(row.environmentId, row.path, true, row.baseRevision)
                    if (existing.body != row.body || existing.status != row.status) {
                        enqueueRowOnBackendLocked(backend, row)
                    }
                    inFlightSnapshots.remove(row.environmentId to row.path)
                }
                row.state == NoteOutboxState.CONFLICT -> {
                    if (existing == null ||
                        existing.body != row.body ||
                        existing.status != row.status ||
                        existing.localUpdatedAt != row.localUpdatedAt
                    ) {
                        enqueueRowOnBackendLocked(backend, row)
                    }
                    val remoteJson = row.current?.let(LiveNotesWireCodec::serializeNoteDocument) ?: "{}"
                    backend.markNoteOutboxConflict(row.environmentId, row.path, remoteJson)
                    inFlightSnapshots.remove(row.environmentId to row.path)
                }
                row.inFlight != null -> {
                    if (existing == null || existing.body != row.body || existing.status != row.status) {
                        enqueueRowOnBackendLocked(backend, row)
                    }
                    if (existing?.inFlight == null) {
                        backend.markNoteOutboxInFlight(row.environmentId, row.path)
                    }
                    inFlightSnapshots[row.environmentId to row.path] = row.inFlight
                }
                existing?.inFlight != null -> {
                    val sentTs = inFlightSnapshots[row.environmentId to row.path]?.localUpdatedAt
                        ?: existing.inFlight.localUpdatedAt
                    if (!row.baseRevision.isNullOrBlank() && row.baseRevision != existing.baseRevision) {
                        backend.ackNoteOutbox(row.environmentId, row.path, sentTs, row.baseRevision)
                        inFlightSnapshots.remove(row.environmentId to row.path)
                    } else {
                        clearInFlightOnBackendLocked(backend, row.environmentId, row.path)
                    }
                }
                else -> enqueueRowOnBackendLocked(backend, row)
            }
            Unit
        } ?: run {
            val tomb = fallbackRevoked[row.environmentId]
            if (tomb != null && (tomb.active || row.localUpdatedAt <= tomb.revokedAtMs)) {
                return@onIoLocked CoreValueResult.Failure("Environment ${row.environmentId} is revoked.", isUnavailable = false)
            }
            fallbackEntries[row.environmentId to row.path] = row
            CoreValueResult.Success(Unit)
        }
    }

    suspend fun removeRow(environmentId: String, path: String): CoreValueResult<Unit> = onIoLocked {
        withRustNotesBackendLocked("Failed to remove note outbox row.") { backend ->
            inFlightSnapshots.remove(environmentId to path)
            backend.removeNoteOutbox(environmentId, path)
            Unit
        } ?: run {
            fallbackEntries.remove(environmentId to path)
            CoreValueResult.Success(Unit)
        }
    }

    suspend fun revokeEnvironment(
        environmentId: String,
        reason: NoteRevocationReason,
        nowMs: Long,
    ): CoreValueResult<NoteRevokedEnvironmentTombstone> = onIoLocked {
        withRustNotesBackendLocked("Failed to revoke notes environment.") { backend ->
            val tombstone = backend.revokeEnvironment(environmentId, reason, nowMs)
            inFlightSnapshots.keys.removeAll { it.first == environmentId }
            tombstone
        } ?: run {
            val prev = fallbackRevoked[environmentId]
            val isActive = reason == NoteRevocationReason.WS_4401 ||
                reason == NoteRevocationReason.ROOM_REVOKED ||
                prev?.active == true
            val tombstone = NoteRevokedEnvironmentTombstone(
                environmentId = environmentId,
                reason = reason,
                revokedAtMs = if (prev == null) nowMs else maxOf(prev.revokedAtMs, nowMs),
                active = isActive,
                generation = (prev?.generation ?: 0L) + 1L,
            )
            fallbackRevoked[environmentId] = tombstone
            fallbackEntries.keys.removeAll { it.first == environmentId }
            CoreValueResult.Success(tombstone)
        }
    }

    suspend fun reinstateEnvironment(environmentId: String): CoreValueResult<NoteRevokedEnvironmentTombstone?> =
        onIoLocked {
            withRustNotesBackendLocked("Failed to reinstate notes environment.") { backend ->
                backend.reinstateEnvironment(environmentId)
            } ?: run {
                val prev = fallbackRevoked[environmentId] ?: return@onIoLocked CoreValueResult.Success(null)
                val updated = prev.copy(active = false)
                fallbackRevoked[environmentId] = updated
                CoreValueResult.Success(updated)
            }
        }

    suspend fun isEnvironmentRevoked(environmentId: String): CoreValueResult<Boolean> = onIoLocked {
        withRustNotesBackendLocked("Failed to query notes environment revocation.") { backend ->
            backend.isEnvironmentRevoked(environmentId)
        } ?: CoreValueResult.Success(fallbackRevoked[environmentId]?.active == true)
    }

    private fun clearInFlightOnBackendLocked(
        backend: RustNotesStoreBackend,
        environmentId: String,
        path: String,
    ): RustNotesStoreBackend {
        inFlightSnapshots.remove(environmentId to path)
        if (backend.clearNoteOutboxInFlight(environmentId, path)) {
            return backend
        }
        // Only re-open from shell cache when no other environment/note is concurrently in-flight,
        // because Rust `open_shell` clears `in_flight` & `in_flight_sent_ts` globally across all rows.
        if (inFlightSnapshots.isEmpty() && (rustOpenedFromShellCache || rustShellReopenHook != null)) {
            when (val reopened = resolveRustBackendLocked(forceReopen = true)) {
                is RustHandleResolution.Ready -> {
                    if (reopened.backend !== backend) runCatching { backend.close() }
                    return reopened.backend
                }
                is RustHandleResolution.OpenFailed -> throw IllegalStateException(reopened.message)
                RustHandleResolution.Unavailable -> Unit
            }
        }
        val existing = backend.listNoteOutbox(environmentId)
            .firstOrNull { it.environmentId == environmentId && it.path == path }
        if (existing != null && existing.inFlight != null) {
            val (preservedTitle, preservedTags) = backend.rawPreservedTitleAndTags(environmentId, path)
            backend.removeNoteOutbox(environmentId, path)
            backend.enqueueNoteOutbox(
                environmentId = existing.environmentId,
                path = existing.path,
                title = preservedTitle,
                body = existing.body,
                status = existing.status,
                tags = preservedTags,
                baseRevision = existing.baseRevision,
                nowMs = existing.localUpdatedAt,
            )
        }
        return backend
    }

    private fun enqueueRowOnBackendLocked(backend: RustNotesStoreBackend, row: NoteOutboxRow) {
        val (preservedTitle, preservedTags) = backend.rawPreservedTitleAndTags(row.environmentId, row.path)
        backend.enqueueNoteOutbox(
            environmentId = row.environmentId,
            path = row.path,
            title = preservedTitle,
            body = row.body,
            status = row.status,
            tags = preservedTags,
            baseRevision = row.baseRevision,
            nowMs = row.localUpdatedAt,
        )
    }

    private fun resolveRustBackendLocked(forceReopen: Boolean = false): RustHandleResolution {
        if (!forceReopen && rustHandleResolved) {
            return rustBackend?.let(RustHandleResolution::Ready) ?: RustHandleResolution.Unavailable
        }
        if (forceReopen && rustShellReopenHook != null) {
            return try {
                val reopened = rustShellReopenHook!!.invoke()
                rustBackend = reopened
                rustHandleResolved = true
                RustHandleResolution.Ready(reopened)
            } catch (err: Throwable) {
                RustHandleResolution.OpenFailed(err.message ?: "Failed to reopen NotesStoreHandle from shell cache.")
            }
        }
        if (!forceReopen && rustShellOpenHook != null) {
            return try {
                val opened = rustShellOpenHook!!.invoke()
                rustBackend = opened
                rustOpenedFromShellCache = true
                rustHandleResolved = true
                RustHandleResolution.Ready(opened)
            } catch (err: Throwable) {
                RustHandleResolution.OpenFailed(err.message ?: "Failed to open durable NotesStoreHandle.")
            }
        }
        val openedPair = try {
            DirectNotesOutboxUniFfi.openFromBridge(runtime.bridge, forceReopen)
        } catch (err: Throwable) {
            return RustHandleResolution.OpenFailed(
                err.message ?: "Failed to open durable NotesStoreHandle with shell cache.",
            )
        }
        if (openedPair != null) {
            rustBackend = openedPair.first
            rustOpenedFromShellCache = openedPair.second
            rustHandleResolved = true
            return RustHandleResolution.Ready(openedPair.first)
        }
        rustHandleResolved = true
        return rustBackend?.let(RustHandleResolution::Ready) ?: RustHandleResolution.Unavailable
    }
}
