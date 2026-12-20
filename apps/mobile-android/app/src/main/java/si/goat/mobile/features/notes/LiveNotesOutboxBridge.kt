package si.goat.mobile.features.notes

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.ffi.UniFFIReflectionSupport
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.devtools.CoreValueResult

/**
 * Durable RS-2 Rust `NotesStoreHandle` bridge (`openWithShellCache`, `note_outbox`, `revoked_envs`)
 * used by [LiveNotesHostCalls] with zero manual Kotlin disk files.
 * All synchronous SQLite FFI operations run off the main thread on [ioDispatcher].
 */
internal class LiveNotesOutboxBridge(
    private val runtime: LiveGoatCoreClientRuntime,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
) {
    private sealed interface RustHandleResolution {
        data class Ready(val handle: Any) : RustHandleResolution
        data object Unavailable : RustHandleResolution
        data class OpenFailed(val message: String) : RustHandleResolution
    }

    private val storeLock = Any()
    private var rustNotesHandle: Any? = null
    private var rustHandleResolved = false
    private var rustOpenedFromShellCache = false
    private var rustWriteFactory: ((String, String, String?, String, String?, List<String>, String?, Long) -> Any)? = null
    private var rustRevocationReasonFactory: ((NoteRevocationReason) -> Any)? = null
    private var rustShellOpenHook: (() -> Any)? = null
    private var rustShellReopenHook: (() -> Any)? = null
    private val inFlightSnapshots = mutableMapOf<Pair<String, String>, NoteSentEdit>()
    private val fallbackEntries = LinkedHashMap<Pair<String, String>, NoteOutboxRow>()
    private val fallbackRevoked = LinkedHashMap<String, NoteRevokedEnvironmentTombstone>()

    fun attachForTest(
        rawHandle: Any?,
        writeFactory: ((
            environmentId: String,
            path: String,
            title: String?,
            body: String,
            status: String?,
            tags: List<String>,
            baseRevision: String?,
            nowMs: Long,
        ) -> Any)? = null,
        revocationReasonFactory: ((NoteRevocationReason) -> Any)? = null,
        onShellOpen: (() -> Any)? = null,
        onShellReopen: (() -> Any)? = null,
    ) = synchronized(storeLock) {
        rustNotesHandle = rawHandle
        rustHandleResolved = rawHandle != null
        rustOpenedFromShellCache = onShellOpen != null || onShellReopen != null
        rustWriteFactory = writeFactory
        rustRevocationReasonFactory = revocationReasonFactory
        rustShellOpenHook = onShellOpen
        rustShellReopenHook = onShellReopen
        inFlightSnapshots.clear()
    }

    private inline fun <T> withRustNotesHandleLocked(
        fallbackMessage: String,
        block: (Any) -> T,
    ): CoreValueResult<T>? = when (val resolved = resolveRustNotesHandleLocked()) {
        RustHandleResolution.Unavailable -> null
        is RustHandleResolution.OpenFailed -> CoreValueResult.Failure(resolved.message, isUnavailable = false)
        is RustHandleResolution.Ready -> runCatching {
            CoreValueResult.Success(block(resolved.handle))
        }.getOrElse { err ->
            CoreValueResult.Failure(err.message ?: fallbackMessage, isUnavailable = false)
        }
    }

    private suspend inline fun <T> onIoLocked(crossinline block: () -> T): T =
        withContext(ioDispatcher) { synchronized(storeLock) { block() } }

    suspend fun listRows(environmentId: String?): CoreValueResult<List<NoteOutboxRow>> = onIoLocked {
        withRustNotesHandleLocked("Failed to list Rust note outbox.") { handle ->
            val raw = UniFFIReflectionSupport.invokeInstance(handle, "listNoteOutbox", environmentId) as? List<*>
                ?: emptyList<Any>()
            raw.mapNotNull { it?.let(::mapFfiOutboxEntryLocked) }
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
        withRustNotesHandleLocked("Failed to enqueue note outbox.") { handle ->
            val write = buildFfiOutboxWrite(
                environmentId = environmentId,
                path = path,
                title = title,
                body = body,
                status = status?.wireName,
                tags = tags,
                baseRevision = baseRevision,
                nowMs = nowMs,
            )
            val entry = UniFFIReflectionSupport.invokeInstance(handle, "enqueueNoteOutbox", write)
                ?: error("NotesStoreHandle.enqueueNoteOutbox returned null")
            mapFfiOutboxEntryLocked(entry)
        }
    }

    suspend fun markInFlightOrNull(environmentId: String, path: String): CoreValueResult<NoteOutboxRow>? =
        onIoLocked {
            withRustNotesHandleLocked("Failed to mark note outbox in-flight.") { handle ->
                val entry = UniFFIReflectionSupport.invokeInstance(handle, "markNoteOutboxInFlight", environmentId, path)
                    ?: error("NotesStoreHandle.markNoteOutboxInFlight returned null")
                val row = mapFfiOutboxEntryLocked(entry)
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
        withRustNotesHandleLocked("Failed to acknowledge note outbox.") { handle ->
            val raw = UniFFIReflectionSupport.invokeInstance(
                handle,
                "ackNoteOutbox",
                environmentId,
                path,
                sentUpdatedAtMs,
                newRevision,
            )
            val mapped = raw?.let(::mapFfiOutboxEntryLocked)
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
        withRustNotesHandleLocked("Failed to mark note conflict.") { handle ->
            val remoteJson = LiveNotesWireCodec.serializeNoteDocument(current)
            val raw = UniFFIReflectionSupport.invokeInstance(
                handle,
                "markNoteOutboxConflict",
                environmentId,
                path,
                remoteJson,
            ) ?: error("NotesStoreHandle.markNoteOutboxConflict returned null")
            inFlightSnapshots.remove(environmentId to path)
            mapFfiOutboxEntryLocked(raw).copy(current = current, inFlight = null)
        }
    }

    suspend fun resolveConflictOrNull(
        environmentId: String,
        path: String,
        keepMine: Boolean,
        newBaseRevision: String?,
    ): CoreValueResult<NoteOutboxRow?>? = onIoLocked {
        withRustNotesHandleLocked("Failed to resolve note conflict.") { handle ->
            val raw = UniFFIReflectionSupport.invokeInstance(
                handle,
                "resolveNoteOutboxConflict",
                environmentId,
                path,
                keepMine,
                newBaseRevision,
            )
            inFlightSnapshots.remove(environmentId to path)
            raw?.let(::mapFfiOutboxEntryLocked)
        }
    }

    suspend fun clearInFlightOrNull(environmentId: String, path: String): CoreValueResult<NoteOutboxRow?>? =
        onIoLocked {
            withRustNotesHandleLocked("Failed to clear in-flight note outbox.") { handle ->
                val refreshedHandle = clearInFlightOnHandleLocked(handle, environmentId, path)
                listRawOutboxEntryLocked(refreshedHandle, environmentId, path)?.let(::mapFfiOutboxEntryLocked)
            }
        }

    suspend fun saveRow(row: NoteOutboxRow): CoreValueResult<Unit> = onIoLocked {
        withRustNotesHandleLocked("Failed to persist note outbox row.") { handle ->
            val rawExisting = listRawOutboxEntryLocked(handle, row.environmentId, row.path)
            val existing = rawExisting?.let(::mapFfiOutboxEntryLocked)
            when {
                existing?.state == NoteOutboxState.CONFLICT && row.state == NoteOutboxState.PENDING -> {
                    UniFFIReflectionSupport.invokeInstance(
                        handle,
                        "resolveNoteOutboxConflict",
                        row.environmentId,
                        row.path,
                        true,
                        row.baseRevision,
                    )
                    if (existing.body != row.body || existing.status != row.status) {
                        enqueueRowOnHandleLocked(handle, row, rawExisting)
                    }
                    inFlightSnapshots.remove(row.environmentId to row.path)
                }
                row.state == NoteOutboxState.CONFLICT -> {
                    if (existing == null ||
                        existing.body != row.body ||
                        existing.status != row.status ||
                        existing.localUpdatedAt != row.localUpdatedAt
                    ) {
                        enqueueRowOnHandleLocked(handle, row, rawExisting)
                    }
                    val remoteJson = row.current?.let(LiveNotesWireCodec::serializeNoteDocument) ?: "{}"
                    UniFFIReflectionSupport.invokeInstance(
                        handle,
                        "markNoteOutboxConflict",
                        row.environmentId,
                        row.path,
                        remoteJson,
                    )
                    inFlightSnapshots.remove(row.environmentId to row.path)
                }
                row.inFlight != null -> {
                    if (existing == null || existing.body != row.body || existing.status != row.status) {
                        enqueueRowOnHandleLocked(handle, row, rawExisting)
                    }
                    if (existing?.inFlight == null) {
                        UniFFIReflectionSupport.invokeInstance(handle, "markNoteOutboxInFlight", row.environmentId, row.path)
                    }
                    inFlightSnapshots[row.environmentId to row.path] = row.inFlight
                }
                existing?.inFlight != null -> {
                    val sentTs = inFlightSnapshots[row.environmentId to row.path]?.localUpdatedAt
                        ?: existing.inFlight.localUpdatedAt
                    if (!row.baseRevision.isNullOrBlank() && row.baseRevision != existing.baseRevision) {
                        UniFFIReflectionSupport.invokeInstance(
                            handle,
                            "ackNoteOutbox",
                            row.environmentId,
                            row.path,
                            sentTs,
                            row.baseRevision,
                        )
                        inFlightSnapshots.remove(row.environmentId to row.path)
                    } else {
                        clearInFlightOnHandleLocked(handle, row.environmentId, row.path)
                    }
                }
                else -> enqueueRowOnHandleLocked(handle, row, rawExisting)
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
        withRustNotesHandleLocked("Failed to remove note outbox row.") { handle ->
            inFlightSnapshots.remove(environmentId to path)
            UniFFIReflectionSupport.invokeInstance(handle, "removeNoteOutbox", environmentId, path)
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
        withRustNotesHandleLocked("Failed to revoke notes environment.") { handle ->
            val ffiReason = rustRevocationReasonFactory?.invoke(reason)
                ?: UniFFIReflectionSupport.enumConstant(
                    "${UniFFINativeClientBridge.PKG}.FfiRevokedEnvReason",
                    reason.ffiEnumName,
                )
            val raw = UniFFIReflectionSupport.invokeInstance(handle, "revokeEnvironment", environmentId, ffiReason, nowMs)
                ?: error("NotesStoreHandle.revokeEnvironment returned null")
            inFlightSnapshots.keys.removeAll { it.first == environmentId }
            mapFfiRevokedTombstone(raw)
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
            withRustNotesHandleLocked("Failed to reinstate notes environment.") { handle ->
                UniFFIReflectionSupport.invokeInstance(handle, "reinstateEnvironment", environmentId)
                    ?.let(::mapFfiRevokedTombstone)
            } ?: run {
                val prev = fallbackRevoked[environmentId] ?: return@onIoLocked CoreValueResult.Success(null)
                val updated = prev.copy(active = false)
                fallbackRevoked[environmentId] = updated
                CoreValueResult.Success(updated)
            }
        }

    suspend fun isEnvironmentRevoked(environmentId: String): CoreValueResult<Boolean> = onIoLocked {
        withRustNotesHandleLocked("Failed to query notes environment revocation.") { handle ->
            UniFFIReflectionSupport.invokeInstance(handle, "isEnvironmentRevoked", environmentId) as? Boolean ?: false
        } ?: CoreValueResult.Success(fallbackRevoked[environmentId]?.active == true)
    }

    private fun clearInFlightOnHandleLocked(handle: Any, environmentId: String, path: String): Any {
        inFlightSnapshots.remove(environmentId to path)
        if (UniFFIReflectionSupport.findMethod(handle.javaClass, "clearNoteOutboxInFlight", 2) != null) {
            UniFFIReflectionSupport.invokeInstance(handle, "clearNoteOutboxInFlight", environmentId, path)
            return handle
        }
        // Only re-open from shell cache when no other environment/note is concurrently in-flight,
        // because Rust `open_shell` clears `in_flight` & `in_flight_sent_ts` globally across all rows.
        if (inFlightSnapshots.isEmpty() && (rustOpenedFromShellCache || rustShellReopenHook != null)) {
            when (val reopened = resolveRustNotesHandleLocked(forceReopen = true)) {
                is RustHandleResolution.Ready -> {
                    if (reopened.handle !== handle) runCatching { (handle as? AutoCloseable)?.close() }
                    return reopened.handle
                }
                is RustHandleResolution.OpenFailed -> throw IllegalStateException(reopened.message)
                RustHandleResolution.Unavailable -> Unit
            }
        }
        val rawExisting = listRawOutboxEntryLocked(handle, environmentId, path)
        val existing = rawExisting?.let(::mapFfiOutboxEntryLocked)
        if (existing != null && existing.inFlight != null) {
            UniFFIReflectionSupport.invokeInstance(handle, "removeNoteOutbox", environmentId, path)
            enqueueRowOnHandleLocked(handle, existing, rawExisting)
        }
        return handle
    }

    private fun enqueueRowOnHandleLocked(handle: Any, row: NoteOutboxRow, rawExisting: Any? = null) {
        val preservedTitle = rawExisting?.let { UniFFIReflectionSupport.readNullableString(it, "title") }
        val preservedTags = rawExisting?.let { raw ->
            (UniFFIReflectionSupport.readProperty(raw, "tags") as? List<*>)?.mapNotNull { it?.toString() }
        }.orEmpty()
        val write = buildFfiOutboxWrite(
            environmentId = row.environmentId,
            path = row.path,
            title = preservedTitle,
            body = row.body,
            status = row.status?.wireName,
            tags = preservedTags,
            baseRevision = row.baseRevision,
            nowMs = row.localUpdatedAt,
        )
        UniFFIReflectionSupport.invokeInstance(handle, "enqueueNoteOutbox", write)
    }

    private fun resolveRustNotesHandleLocked(forceReopen: Boolean = false): RustHandleResolution {
        if (!forceReopen && rustHandleResolved) {
            return rustNotesHandle?.let(RustHandleResolution::Ready) ?: RustHandleResolution.Unavailable
        }
        if (forceReopen && rustShellReopenHook != null) {
            return try {
                val reopened = rustShellReopenHook!!.invoke()
                rustNotesHandle = reopened
                rustHandleResolved = true
                RustHandleResolution.Ready(reopened)
            } catch (err: Throwable) {
                RustHandleResolution.OpenFailed(err.message ?: "Failed to reopen NotesStoreHandle from shell cache.")
            }
        }
        if (!forceReopen && rustShellOpenHook != null) {
            return try {
                val opened = rustShellOpenHook!!.invoke()
                rustNotesHandle = opened
                rustOpenedFromShellCache = true
                rustHandleResolved = true
                RustHandleResolution.Ready(opened)
            } catch (err: Throwable) {
                RustHandleResolution.OpenFailed(err.message ?: "Failed to open durable NotesStoreHandle.")
            }
        }
        val shellCache = LiveGoatCoreClientProjections.resolveRustSubHandle(runtime.bridge, "shellCache")
        if (shellCache != null) {
            val handleClass = UniFFIReflectionSupport.loadClassOrNull("${UniFFINativeClientBridge.PKG}.NotesStoreHandle")
            if (handleClass != null) {
                try {
                    val opened = LiveGoatCoreClientProjections.invokeCompanionOrStatic(
                        handleClass,
                        "openWithShellCache",
                        "default",
                        shellCache,
                    )
                    if (opened != null) {
                        rustNotesHandle = opened
                        rustOpenedFromShellCache = true
                        rustHandleResolved = true
                        return RustHandleResolution.Ready(opened)
                    }
                } catch (_: NoSuchMethodException) {
                    // Older binding without RS-2 openWithShellCache: fall through to NativeClientHandle.notes().
                } catch (err: Throwable) {
                    return RustHandleResolution.OpenFailed(
                        err.message ?: "Failed to open durable NotesStoreHandle with shell cache.",
                    )
                }
            }
        }
        if (!forceReopen) {
            val direct = LiveGoatCoreClientProjections.resolveRustSubHandle(runtime.bridge, "notes")
            if (direct != null) {
                rustNotesHandle = direct
                rustOpenedFromShellCache = false
                rustHandleResolved = true
                return RustHandleResolution.Ready(direct)
            }
        }
        rustHandleResolved = true
        return rustNotesHandle?.let(RustHandleResolution::Ready) ?: RustHandleResolution.Unavailable
    }

    private fun buildFfiOutboxWrite(
        environmentId: String,
        path: String,
        title: String?,
        body: String,
        status: String?,
        tags: List<String>,
        baseRevision: String?,
        nowMs: Long,
    ): Any {
        rustWriteFactory?.let { return it(environmentId, path, title, body, status, tags, baseRevision, nowMs) }
        return UniFFIReflectionSupport.constructRecord(
            UniFFIReflectionSupport.requireClass("${UniFFINativeClientBridge.PKG}.FfiNoteOutboxWrite"),
            environmentId,
            path,
            title,
            body,
            status,
            tags,
            baseRevision,
            nowMs,
        )
    }

    private fun listRawOutboxEntryLocked(handle: Any, environmentId: String, path: String): Any? {
        val raw = UniFFIReflectionSupport.invokeInstance(handle, "listNoteOutbox", environmentId) as? List<*> ?: return null
        return raw.firstOrNull { item ->
            item != null &&
                UniFFIReflectionSupport.readString(item, "environmentId") == environmentId &&
                UniFFIReflectionSupport.readString(item, "path") == path
        }
    }

    private fun mapFfiOutboxEntryLocked(raw: Any): NoteOutboxRow {
        val envId = UniFFIReflectionSupport.readString(raw, "environmentId")
        val path = UniFFIReflectionSupport.readString(raw, "path")
        val body = UniFFIReflectionSupport.readString(raw, "body")
        val statusStr = UniFFIReflectionSupport.readNullableString(raw, "status")?.lowercase()
        val status = NoteStatus.entries.firstOrNull { it.wireName == statusStr }
        val baseRevision = UniFFIReflectionSupport.readNullableString(raw, "baseRevision")
        val localUpdatedAt = UniFFIReflectionSupport.readLong(raw, "localUpdatedAtMs", 0L)
        val stateName = UniFFIReflectionSupport.readProperty(raw, "state")?.toString()?.uppercase()
        val state = if (stateName == "CONFLICT") NoteOutboxState.CONFLICT else NoteOutboxState.PENDING
        val conflictRemoteJson = UniFFIReflectionSupport.readNullableString(raw, "conflictRemoteJson")
        val current = conflictRemoteJson?.takeIf { it.isNotBlank() }?.let { LiveNotesWireCodec.deserializeNoteDocument(path, it) }
        val inFlight = if (UniFFIReflectionSupport.readBoolean(raw, "inFlight", false)) {
            inFlightSnapshots[envId to path] ?: NoteSentEdit(body, status, baseRevision, localUpdatedAt)
        } else {
            null
        }
        return NoteOutboxRow(
            environmentId = envId,
            path = path,
            body = body,
            status = status,
            baseRevision = baseRevision,
            localUpdatedAt = localUpdatedAt,
            state = state,
            current = current,
            inFlight = inFlight,
        )
    }

    private fun mapFfiRevokedTombstone(raw: Any): NoteRevokedEnvironmentTombstone =
        NoteRevokedEnvironmentTombstone(
            environmentId = UniFFIReflectionSupport.readString(raw, "environmentId"),
            reason = NoteRevocationReason.fromFfiName(UniFFIReflectionSupport.readProperty(raw, "reason")?.toString()),
            revokedAtMs = UniFFIReflectionSupport.readLong(raw, "revokedAtMs", 0L),
            active = UniFFIReflectionSupport.readBoolean(raw, "active", false),
            generation = UniFFIReflectionSupport.readLong(raw, "generation", 0L),
        )
}
