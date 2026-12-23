package si.goat.mobile.features.settings.memory

import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.MEMORY_FORGOTTEN_PREFIX
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settings.SettingsConfirmation
import si.goat.mobile.features.settings.SettingsMemoryItem
import si.goat.mobile.features.settings.SettingsSuiteLoadState
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteUiState
import si.goat.mobile.features.settings.visibleSnapshot

/**
 * Memory forget presentation, queued undo, conflict handling, and interrupted restore recovery.
 * RN truth:
 * - apps/mobile/src/features/settings/SettingsMemoryRouteScreen.tsx:275-308, 375-385, 1484-1515
 * - apps/mobile/src/features/settings/MemoryV2Screen.tsx:579-610, 799-888, 943-957
 * - apps/mobile/src/features/settings/memoryUndoQueue.ts:1-59
 * - apps/mobile/src/features/settings/InterruptedMemoryUndoNotice.tsx:12-70
 * - apps/mobile/src/features/settings/Goat2Memory.ts:20-33
 * - packages/client-runtime/src/memoryPresentation.ts:26-27, 39-71, 196-209
 */
enum class MemoryForgetOutcome { DELETED, NOOP, REJECTED, UNKNOWN }

enum class MemoryUndoResult { RESTORED, CONFLICT }

data class MemoryRemovedBackup(
    val memoryId: String,
    val environmentId: String,
    val path: String,
    val content: String,
    val deviceId: String,
    val machine: String,
)

data class MemoryPendingUndo(
    val memoryId: String,
    val environmentId: String,
    val path: String,
    val content: String,
    val deviceId: String,
    val machine: String,
    val queued: Boolean = false,
    val failed: Boolean = false,
) {
    val displayName: String
        get() = path.substringAfterLast('/').ifBlank { path.ifBlank { memoryId } }
}

data class MemoryInterruptedUndoNotice(
    val name: String,
    val deviceId: String,
    val machine: String,
)

/** Persists queued undo metadata across process restarts (RN memoryUndoQueue.ts:4-59). */
interface MemoryUndoNoticeStore {
    fun save(notice: MemoryInterruptedUndoNotice)
    fun read(): MemoryInterruptedUndoNotice?
    fun clear()
}

/**
 * In-memory [MemoryUndoNoticeStore] for unit tests and context-less fallbacks.
 * Production Settings screens inject [SharedPreferencesMemoryUndoNoticeStore] via
 * [SettingsSuiteViewModelHolder] so queued undos survive process restarts (N8-207).
 */
class InMemoryUndoNoticeStore(
    initial: MemoryInterruptedUndoNotice? = null,
) : MemoryUndoNoticeStore {
    private var stored: MemoryInterruptedUndoNotice? = initial
    override fun save(notice: MemoryInterruptedUndoNotice) { stored = notice }
    override fun read(): MemoryInterruptedUndoNotice? = stored
    override fun clear() { stored = null }
}

object SettingsMemoryPresentation {
    /** packages/client-runtime/src/memoryPresentation.ts:26-27. */
    const val FORGET_NOTICE =
        "The provider's original conversation stays, but forgotten content is never imported again."
    const val INTERRUPTED_TITLE = "Memory restore interrupted"
    const val RESTORE_FAILED_LINE = "Could not restore this file. Please try again."
    const val QUEUE_NO_DEVICE_ID = "Could not queue the restore without a device ID."
    const val ALREADY_QUEUED_ERROR = "A restore is already queued"
    const val WHICH_COMPUTER = "More than one computer has this file. Open Memory for one computer and remove it there."
    const val CANCEL_LABEL = "Cancel"
    const val DISMISS_LABEL = "Dismiss"
    const val UNDO_ACTION_ID = "memory.undo.primary"
    const val UNDO_CANCEL_ID = "memory.undo.cancel"
    const val DISMISS_INTERRUPTED_ID = "memory.undo.dismissInterrupted"

    /** RN SettingsMemoryRouteScreen.tsx:1503-1506. */
    fun forgetConfirmMessage(imported: Boolean): String =
        if (imported) {
            "Forget this memory and its derived content? $FORGET_NOTICE"
        } else {
            "Forget this memory and its derived content?"
        }

    /** packages/client-runtime/src/memoryPresentation.ts:196-209. */
    fun presentForgetOutcome(outcome: MemoryForgetOutcome): String = when (outcome) {
        MemoryForgetOutcome.REJECTED -> "Forget request rejected"
        MemoryForgetOutcome.DELETED, MemoryForgetOutcome.NOOP -> "Forget request applied"
        MemoryForgetOutcome.UNKNOWN -> "Check the forget result"
    }

    /** RN MemoryV2Screen.tsx:946 & SettingsMemoryRouteScreen.tsx:296. */
    fun undoBannerTitle(undo: MemoryPendingUndo): String =
        if (undo.queued && !undo.failed) {
            "Will restore ${undo.displayName} when reconnected"
        } else {
            "Removed ${undo.displayName}"
        }

    /** RN MemoryV2Screen.tsx:948. */
    fun undoPrimaryLabel(undo: MemoryPendingUndo): String = when {
        undo.failed -> "Try again"
        undo.queued -> CANCEL_LABEL
        else -> "Undo"
    }

    /** RN MemoryV2Screen.tsx:955. */
    fun undoFooter(undo: MemoryPendingUndo): String? =
        if (!undo.queued) {
            "To restore it later, open GOAT on ${undo.machine.ifBlank { "your computer" }}."
        } else {
            null
        }

    /** RN MemoryV2Screen.tsx:853-857. */
    fun restoredNotice(displayName: String, result: MemoryUndoResult): String = when (result) {
        MemoryUndoResult.CONFLICT -> "A file with that name exists again; nothing was overwritten."
        MemoryUndoResult.RESTORED -> "Restored $displayName"
    }

    /** RN InterruptedMemoryUndoNotice.tsx:18. */
    fun interruptedMessage(notice: MemoryInterruptedUndoNotice): String =
        "GOAT closed before the restore of ${notice.name} was confirmed. Check ${notice.machine} and remove it again if needed."
}

/** A forgotten file leaves no editor, search hit or undo behind, or "Undo" would write the forgotten text back. */
internal fun SettingsSuiteUiState.afterPermanentForget(
    forgotten: SettingsConfirmation.ForgetMemory,
    snapshot: SettingsSuiteSnapshot,
): SettingsSuiteUiState = copy(
    loadState = SettingsSuiteLoadState.Loaded(snapshot),
    memoryV2Editor = memoryV2Editor?.takeUnless { it.environmentId == forgotten.environmentId && it.path == forgotten.memoryId },
    memoryV2SearchHits = if (memoryV2SearchHits.none { it.path == forgotten.memoryId }) memoryV2SearchHits else SettingsMemoryV2SearchResults(
        memoryV2SearchHits.filterNot { it.path == forgotten.memoryId },
        (memoryV2SearchHits as? SettingsMemoryV2SearchResults)?.incomplete == true,
    ),
    memoryUndo = memoryUndo?.takeUnless { it.environmentId == forgotten.environmentId && it.path == forgotten.memoryId },
    statusBannerMessage = "$MEMORY_FORGOTTEN_PREFIX${forgotten.memoryId}.",
    actionErrorMessage = null,
)

internal enum class MemoryReconnectAction { NONE, RUN_RESTORE, CANCEL_DEVICE_MISMATCH }

internal object MemoryUndoController {
    /** Consume a persisted interrupted undo notice once at launch when no active queue exists. */
    fun takeInterruptedNotice(
        store: MemoryUndoNoticeStore,
        activeUndo: MemoryPendingUndo?,
    ): MemoryInterruptedUndoNotice? {
        if (activeUndo != null) return null
        val stored = store.read() ?: return null
        store.clear()
        return stored
    }

    fun environmentDeviceId(snapshot: SettingsSuiteSnapshot, environmentId: String): String? =
        snapshot.environments.firstOrNull { it.id == environmentId }?.penTarget?.takeIf { it.isNotBlank() }

    /** RN MemoryV2Screen.tsx:880-887: fence queued restore by deviceId before running on reconnect. */
    fun reconnectAction(
        pending: MemoryPendingUndo?,
        snapshot: SettingsSuiteSnapshot,
    ): MemoryReconnectAction {
        if (pending == null || !pending.queued) return MemoryReconnectAction.NONE
        val env = snapshot.environments.firstOrNull { it.id == pending.environmentId } ?: return MemoryReconnectAction.NONE
        if (!env.connected) return MemoryReconnectAction.NONE
        val liveDeviceId = env.penTarget?.takeIf { it.isNotBlank() }
        if (liveDeviceId != null && liveDeviceId != pending.deviceId) {
            return MemoryReconnectAction.CANCEL_DEVICE_MISMATCH
        }
        return if (!pending.failed) MemoryReconnectAction.RUN_RESTORE else MemoryReconnectAction.NONE
    }
}

internal object PreviewMemoryUndoHelpers {
    fun removeWithUndo(
        snapshot: SettingsSuiteSnapshot,
        environmentId: String,
        memoryId: String,
    ): M4CResult<Pair<SettingsSuiteSnapshot, MemoryRemovedBackup>> {
        val item = snapshot.memory
            .firstOrNull { it.id == memoryId && (environmentId.isBlank() || it.environmentId == null || it.environmentId == environmentId) }
            ?: return M4CResult.Failure(M4CServiceError.NotFound("Memory"))
        val resolvedEnvId = item.environmentId ?: environmentId
        val env = snapshot.environments.firstOrNull { it.id == resolvedEnvId }
        val backup = MemoryRemovedBackup(
            memoryId = item.id,
            environmentId = resolvedEnvId,
            path = item.path.ifBlank { item.id },
            content = item.text,
            deviceId = item.deviceId ?: env?.penTarget.orEmpty(),
            machine = env?.label ?: "your computer",
        )
        val next = snapshot.copy(memory = snapshot.memory.filterNot { it.id == memoryId && it.environmentId == item.environmentId })
        return M4CResult.Success(next to backup)
    }

    fun undoRemove(
        snapshot: SettingsSuiteSnapshot,
        environmentId: String,
        path: String,
        content: String,
    ): M4CResult<Pair<SettingsSuiteSnapshot, MemoryUndoResult>> {
        val conflict = snapshot.memory.any {
            (it.environmentId == environmentId || it.environmentId == null) &&
                (it.path == path || it.id == path)
        }
        if (conflict) {
            return M4CResult.Success(snapshot to MemoryUndoResult.CONFLICT)
        }
        val restored = SettingsMemoryItem(
            id = path,
            text = content,
            scope = "machine",
            environmentId = environmentId.ifBlank { null },
            path = path,
        )
        val next = snapshot.copy(memory = snapshot.memory + restored)
        return M4CResult.Success(next to MemoryUndoResult.RESTORED)
    }
}

internal object MemoryUndoRunner {
    suspend fun forgetWithUndo(
        service: SettingsSuiteService,
        currentState: SettingsSuiteUiState,
        memoryId: String,
        environmentId: String? = null,
    ): SettingsSuiteUiState = forgetWithUndoTransform(service, currentState, memoryId, environmentId)(currentState)

    /**
     * Runs `removeMemoryWithUndo` and returns an atomic state transform so concurrent edits to
     * unrelated [SettingsSuiteUiState] fields (`activeMutations`, `query`, `scope`, `memoryV2Editor`)
     * are never clobbered when the RPC resolves (`S1-P1-15`).
     *
     * Every computer has a USER.md and a MEMORY.md of its own, so [environmentId] says which file is meant. Without it a
     * file that several computers hold is not removed at all.
     */
    suspend fun forgetWithUndoTransform(
        service: SettingsSuiteService,
        startState: SettingsSuiteUiState,
        memoryId: String,
        environmentId: String? = null,
    ): (SettingsSuiteUiState) -> SettingsSuiteUiState {
        if (startState.memoryUndo?.queued == true) {
            return { latest -> latest.copy(actionErrorMessage = SettingsMemoryPresentation.ALREADY_QUEUED_ERROR) }
        }
        val snapshot = startState.visibleSnapshot ?: return { it }
        val holders = snapshot.memory.filter { it.id == memoryId }.mapTo(LinkedHashSet()) { it.environmentId.orEmpty() }
        if (environmentId == null && holders.size > 1) {
            return { latest -> latest.copy(actionErrorMessage = SettingsMemoryPresentation.WHICH_COMPUTER) }
        }
        val envId = environmentId ?: holders.singleOrNull().orEmpty()
        return when (val result = service.removeMemoryWithUndo(envId, memoryId)) {
            is M4CResult.Success -> {
                val (nextSnapshot, backup) = result.value
                { latest ->
                    latest.copy(
                        loadState = SettingsSuiteLoadState.Loaded(nextSnapshot),
                        memoryUndo = MemoryPendingUndo(
                            memoryId = backup.memoryId,
                            environmentId = backup.environmentId,
                            path = backup.path,
                            content = backup.content,
                            deviceId = backup.deviceId,
                            machine = backup.machine,
                        ),
                        actionErrorMessage = null,
                    )
                }
            }
            is M4CResult.Failure -> { latest -> latest.copy(actionErrorMessage = result.error.message) }
        }
    }

    suspend fun runUndoOrQueue(
        service: SettingsSuiteService,
        store: MemoryUndoNoticeStore,
        currentState: SettingsSuiteUiState,
    ): SettingsSuiteUiState = runUndoOrQueueTransform(service, store, currentState)(currentState)

    /**
     * Runs `undoRemoveMemory` (or queues when offline) and returns an atomic state transform so
     * concurrent [SettingsSuiteUiState] edits are preserved (`S1-P1-15`).
     */
    suspend fun runUndoOrQueueTransform(
        service: SettingsSuiteService,
        store: MemoryUndoNoticeStore,
        startState: SettingsSuiteUiState,
    ): (SettingsSuiteUiState) -> SettingsSuiteUiState {
        val undo = startState.memoryUndo ?: return { it }
        val snapshot = startState.visibleSnapshot ?: return { it }
        val env = snapshot.environments.firstOrNull { it.id == undo.environmentId }
        val online = env == null || env.connected
        if (!online) {
            if (undo.deviceId.isBlank()) {
                return { latest -> latest.copy(actionErrorMessage = SettingsMemoryPresentation.QUEUE_NO_DEVICE_ID) }
            }
            store.save(MemoryInterruptedUndoNotice(undo.displayName, undo.deviceId, undo.machine))
            return { latest ->
                latest.copy(
                    memoryUndo = undo.copy(queued = true, failed = false),
                    actionErrorMessage = null,
                )
            }
        }
        return when (val result = service.undoRemoveMemory(undo.environmentId, undo.path, undo.content)) {
            is M4CResult.Success -> {
                if (undo.queued) store.clear()
                val (nextSnapshot, outcome) = result.value
                { latest ->
                    latest.copy(
                        loadState = SettingsSuiteLoadState.Loaded(nextSnapshot),
                        memoryUndo = null,
                        actionErrorMessage = null,
                        statusBannerMessage = SettingsMemoryPresentation.restoredNotice(undo.displayName, outcome),
                    )
                }
            }
            is M4CResult.Failure -> { latest ->
                latest.copy(
                    memoryUndo = undo.copy(failed = true),
                    actionErrorMessage = SettingsMemoryPresentation.RESTORE_FAILED_LINE,
                )
            }
        }
    }
}
