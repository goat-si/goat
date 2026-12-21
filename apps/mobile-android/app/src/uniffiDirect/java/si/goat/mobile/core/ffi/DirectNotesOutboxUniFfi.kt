package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.CacheShellHandle
import expo.modules.goatpenrs.core.FfiNoteOutboxEntry
import expo.modules.goatpenrs.core.FfiNoteOutboxState
import expo.modules.goatpenrs.core.FfiNoteOutboxWrite
import expo.modules.goatpenrs.core.FfiRevokedEnvReason
import expo.modules.goatpenrs.core.FfiRevokedEnvTombstone
import expo.modules.goatpenrs.core.NotesStoreHandle
import si.goat.mobile.features.notes.LiveNotesWireCodec
import si.goat.mobile.features.notes.NoteOutboxRow
import si.goat.mobile.features.notes.NoteOutboxState
import si.goat.mobile.features.notes.NoteRevocationReason
import si.goat.mobile.features.notes.NoteRevokedEnvironmentTombstone
import si.goat.mobile.features.notes.NoteSentEdit
import si.goat.mobile.features.notes.NoteStatus

/**
 * Direct compile-time UniFFI adapter (zero reflection, 100% R8-safe) for `NotesStoreHandle`.
 */
internal object DirectNotesOutboxUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = true

    fun openFromBridge(
        bridge: NativeClientBridge,
        forceShellReopen: Boolean,
    ): Pair<RustNotesStoreBackend, Boolean>? {
        val uniffiBridge = bridge as? UniFFINativeClientBridge ?: return null
        return uniffiBridge.openNotesStoreBackend(forceShellReopen)
    }

    internal fun openWithShellCache(shellCache: CacheShellHandle): RustNotesStoreBackend =
        DirectNotesStoreBackend(NotesStoreHandle.openWithShellCache("default", shellCache))

    internal fun wrap(handle: NotesStoreHandle): RustNotesStoreBackend =
        DirectNotesStoreBackend(handle)

    private class DirectNotesStoreBackend(
        private val handle: NotesStoreHandle,
    ) : RustNotesStoreBackend {

        override fun listNoteOutbox(environmentId: String?): List<NoteOutboxRow> =
            handle.listNoteOutbox(environmentId).map(::mapEntry)

        override fun enqueueNoteOutbox(
            environmentId: String,
            path: String,
            title: String?,
            body: String,
            status: NoteStatus?,
            tags: List<String>,
            baseRevision: String?,
            nowMs: Long,
        ): NoteOutboxRow {
            val write = FfiNoteOutboxWrite(
                environmentId = environmentId,
                path = path,
                title = title,
                body = body,
                status = status?.wireName,
                tags = tags,
                baseRevision = baseRevision,
                nowMs = nowMs.coerceAtLeast(0L).toULong(),
            )
            return mapEntry(handle.enqueueNoteOutbox(write))
        }

        override fun markNoteOutboxInFlight(environmentId: String, path: String): NoteOutboxRow =
            mapEntry(handle.markNoteOutboxInFlight(environmentId, path))

        override fun ackNoteOutbox(
            environmentId: String,
            path: String,
            sentUpdatedAtMs: Long,
            newRevision: String,
        ): NoteOutboxRow? = handle.ackNoteOutbox(
            environmentId = environmentId,
            path = path,
            sentUpdatedAtMs = sentUpdatedAtMs.coerceAtLeast(0L).toULong(),
            newRevision = newRevision,
        )?.let(::mapEntry)

        override fun markNoteOutboxConflict(
            environmentId: String,
            path: String,
            remoteJson: String,
        ): NoteOutboxRow = mapEntry(handle.markNoteOutboxConflict(environmentId, path, remoteJson))

        override fun resolveNoteOutboxConflict(
            environmentId: String,
            path: String,
            keepMine: Boolean,
            newBaseRevision: String?,
        ): NoteOutboxRow? = handle.resolveNoteOutboxConflict(
            environmentId = environmentId,
            path = path,
            keepMine = keepMine,
            newBaseRevision = newBaseRevision,
        )?.let(::mapEntry)

        override fun removeNoteOutbox(environmentId: String, path: String) {
            handle.removeNoteOutbox(environmentId, path)
        }

        override fun revokeEnvironment(
            environmentId: String,
            reason: NoteRevocationReason,
            nowMs: Long,
        ): NoteRevokedEnvironmentTombstone {
            val ffiReason = when (reason) {
                NoteRevocationReason.WS_4401 -> FfiRevokedEnvReason.WS4401
                NoteRevocationReason.ROOM_REVOKED -> FfiRevokedEnvReason.ROOM_REVOKED
                NoteRevocationReason.SEALED_KEY_LOST -> FfiRevokedEnvReason.SEALED_KEY_LOST
                NoteRevocationReason.ENVIRONMENT_REMOVED -> FfiRevokedEnvReason.ENVIRONMENT_REMOVED
            }
            return mapTombstone(handle.revokeEnvironment(environmentId, ffiReason, nowMs.coerceAtLeast(0L).toULong()))
        }

        override fun reinstateEnvironment(environmentId: String): NoteRevokedEnvironmentTombstone? =
            handle.reinstateEnvironment(environmentId)?.let(::mapTombstone)

        override fun isEnvironmentRevoked(environmentId: String): Boolean =
            handle.isEnvironmentRevoked(environmentId)

        override fun rawPreservedTitleAndTags(environmentId: String, path: String): Pair<String?, List<String>> {
            val match = handle.listNoteOutbox(environmentId)
                .firstOrNull { it.environmentId == environmentId && it.path == path }
            return match?.title to match?.tags.orEmpty()
        }

        override fun close() {
            runCatching { handle.close() }
        }

        private fun mapEntry(raw: FfiNoteOutboxEntry): NoteOutboxRow {
            val statusStr = raw.status?.lowercase()
            val status = NoteStatus.entries.firstOrNull { it.wireName == statusStr }
            val localUpdatedAt = raw.localUpdatedAtMs.toLong()
            val state = if (raw.state == FfiNoteOutboxState.CONFLICT) {
                NoteOutboxState.CONFLICT
            } else {
                NoteOutboxState.PENDING
            }
            val current = raw.conflictRemoteJson?.takeIf { it.isNotBlank() }?.let {
                LiveNotesWireCodec.deserializeNoteDocument(raw.path, it)
            }
            val inFlight = if (raw.inFlight) {
                NoteSentEdit(raw.body, status, raw.baseRevision, localUpdatedAt)
            } else {
                null
            }
            return NoteOutboxRow(
                environmentId = raw.environmentId,
                path = raw.path,
                body = raw.body,
                status = status,
                baseRevision = raw.baseRevision,
                localUpdatedAt = localUpdatedAt,
                state = state,
                current = current,
                inFlight = inFlight,
            )
        }

        private fun mapTombstone(raw: FfiRevokedEnvTombstone): NoteRevokedEnvironmentTombstone =
            NoteRevokedEnvironmentTombstone(
                environmentId = raw.environmentId,
                reason = NoteRevocationReason.fromFfiName(raw.reason.name),
                revokedAtMs = raw.revokedAtMs.toLong(),
                active = raw.active,
                generation = raw.generation.toLong(),
            )
    }
}
