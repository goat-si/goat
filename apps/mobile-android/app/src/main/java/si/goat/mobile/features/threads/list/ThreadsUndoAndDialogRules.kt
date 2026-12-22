package si.goat.mobile.features.threads.list

/** RN `features/home/thread-undo-notice.ts:46` — 5 second auto-dismiss window. */
const val THREAD_UNDO_NOTICE_DURATION_MS: Long = 5_000L

/** RN `features/threads/thread-title-rename.ts:1-14`. */
sealed interface ThreadTitleRenameResolution {
    data class Rename(val title: String) : ThreadTitleRenameResolution
    data object Noop : ThreadTitleRenameResolution
    data object RejectEmpty : ThreadTitleRenameResolution
}

/** Pure port of RN `resolveThreadTitleRename` (`features/threads/thread-title-rename.ts:6-14`). */
fun resolveThreadTitleRename(title: String, originalTitle: String): ThreadTitleRenameResolution {
    val trimmed = title.trim()
    if (trimmed.isEmpty()) return ThreadTitleRenameResolution.RejectEmpty
    if (trimmed == originalTitle) return ThreadTitleRenameResolution.Noop
    return ThreadTitleRenameResolution.Rename(trimmed)
}

/**
 * Pure port of RN `threadDeletionMessage` (`features/home/useThreadListActions.ts:255-287`).
 *
 * [softDeleteReceipts] is the host's own `host_status.softDeleteReceipts`: only true promises 7 days of recovery,
 * false says the delete is permanent, and null (no answer yet, or an older host) promises nothing.
 */
fun formatThreadDeletionMessage(
    title: String,
    isRemoteMachine: Boolean,
    remoteMachineName: String?,
    softDeleteReceipts: Boolean?,
): String {
    if (isRemoteMachine) {
        val machine = remoteMachineName?.trim()?.takeIf { it.isNotEmpty() } ?: "its machine"
        return "“$title” is deleted on $machine. Only $machine can restore it, from its Recently deleted list if it keeps one."
    }
    if (softDeleteReceipts == false) {
        return "“$title” and its conversation history are deleted permanently."
    }
    if (softDeleteReceipts != true) {
        return "“$title” may be deleted permanently: the paired host has not said whether it keeps deleted threads for 7 days."
    }
    return "“$title” moves to Recently deleted. You can restore it for 7 days from Settings › Memory & Storage › Archived threads on your computer."
}

/** RN `features/home/ThreadUndoNotice.tsx:86-89`, `thread-undo-notice.ts:4-8`. */
enum class ThreadUndoActionKind(val message: String) {
    SETTLED("Settled thread"),
    SNOOZED("Snoozed thread"),
    UNPINNED("Unpinned thread"),
    DELETED("Deleted thread"),
}

/** RN `packages/goat2-client/src/shared/threadUndo.ts:38-42`. */
sealed interface ThreadUndoStep {
    data object Unsettle : ThreadUndoStep
    data object Unsnooze : ThreadUndoStep
    data class Pin(val restoreOrderKey: String?) : ThreadUndoStep
    data class Snooze(val snoozedUntilEpochMs: Long) : ThreadUndoStep

    /** Restores a deleted thread from the receipt its host keeps for 7 days. */
    data class RestoreDeleted(val environmentId: String, val receiptId: String) : ThreadUndoStep
}

data class ThreadUndoNoticeState(
    val id: Long,
    val threadId: String,
    val kind: ThreadUndoActionKind,
    val steps: List<ThreadUndoStep>,
) {
    val message: String get() = kind.message
}

/**
 * Pure port of RN `planThreadUndo` (`packages/goat2-client/src/shared/threadUndo.ts:46-66`).
 * Pinning clears snooze on the server, so snooze restoration always follows pin restoration.
 */
fun planThreadUndo(
    kind: ThreadUndoActionKind,
    wasPinned: Boolean = false,
    pinOrderKey: String? = null,
    snoozedUntilEpochMs: Long? = null,
    restoreDeleted: ThreadUndoStep.RestoreDeleted? = null,
): List<ThreadUndoStep> = when (kind) {
    ThreadUndoActionKind.DELETED -> listOfNotNull(restoreDeleted)
    ThreadUndoActionKind.SNOOZED -> listOf(ThreadUndoStep.Unsnooze)
    ThreadUndoActionKind.UNPINNED -> buildList {
        add(ThreadUndoStep.Pin(pinOrderKey))
        if (snoozedUntilEpochMs != null) add(ThreadUndoStep.Snooze(snoozedUntilEpochMs))
    }
    ThreadUndoActionKind.SETTLED -> buildList {
        add(ThreadUndoStep.Unsettle)
        if (wasPinned) add(ThreadUndoStep.Pin(pinOrderKey))
        if (snoozedUntilEpochMs != null) add(ThreadUndoStep.Snooze(snoozedUntilEpochMs))
    }
}

/** RN `lib/copyThreadReference.ts` plain clipboard fallback format. */
fun formatCopyThreadReference(threadId: String, title: String): String = "$title ($threadId)"
