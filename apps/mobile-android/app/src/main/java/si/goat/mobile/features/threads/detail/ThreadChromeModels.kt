package si.goat.mobile.features.threads.detail

import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus

/**
 * Presentation models for the thread header chrome (RN `ThreadHeader.tsx`, `ThreadRouteScreen.tsx`,
 * `useSideChatHeader.ts`, `threadContentPresentation.ts`, `threadBoardEntry.ts`), mirrored from
 * iOS `GoatCoreThreadChromeModels.swift`.
 *
 * Models containing standard Kotlin collections intentionally omit `@Immutable` so Compose
 * strong-skipping stability remains truthful.
 */

/** A saved project script with its RN `projectScriptMenuLabel` already applied. */
data class ThreadProjectScript(
    val id: String,
    val label: String,
    val command: String,
    val symbolName: String = "play",
    /** Saved in GOAT. The terminal looks the others up in the checkout's goat.json. */
    val isSavedInGoat: Boolean = false,
)

/** The thread's Board summary while its board is available (RN `BoardEntry`, `threadBoardEntry.ts:9-15`). */
data class ThreadBoardEntrySummary(
    val boardId: String,
    val needsYou: Int,
    val active: Int,
)

/** How the thread relates to side chats (RN `useSideChatHeader.ts:86-121`). */
sealed interface ThreadSideChatRole {
    /** Main thread; [canOpen] is RN's `canOpenSideChat && canStartSideChat(thread)`. */
    data class MainThread(val canOpen: Boolean) : ThreadSideChatRole

    /** Side chat; [hasParent] enables "Back to main thread", [canArchive] enables "Archive side chat". */
    data class SideChat(
        val hasParent: Boolean,
        val canArchive: Boolean,
        val subtitle: String?,
    ) : ThreadSideChatRole
}

/** Thread feed readiness (RN `ThreadContentPresentation["kind"]`, `threadContentPresentation.ts:4-11`). */
enum class ThreadContentKind {
    READY,
    LOADING,
    UNAVAILABLE,
}

/**
 * Pure header presentation derived from the selected route, thread detail, board binding and workspace.
 * Names mirror iOS `ThreadChromeSnapshot` (`GoatCoreThreadChromeModels.swift`).
 */
data class ThreadChromeSnapshot(
    val threadId: String,
    val environmentId: String = "",
    val isDraft: Boolean = false,
    val hasThreadCwd: Boolean = false,
    val hasWorkspaceRoot: Boolean = false,
    val canOpenTerminal: Boolean = false,
    val isComputerOnline: Boolean = false,
    val canOperateTerminal: Boolean = false,
    val liveTerminalCount: Int = 0,
    val localWorkspaceAvailable: Boolean = true,
    val mergeTarget: String? = null,
    val projectScripts: List<ThreadProjectScript> = emptyList(),
    val board: ThreadBoardEntrySummary? = null,
    val sideChat: ThreadSideChatRole = ThreadSideChatRole.MainThread(canOpen = false),
    val remoteManagementReason: String? = null,
    val canReadComputerUseHistory: Boolean = false,
    val followAvailable: Boolean = false,
    val projectTitle: String? = null,
    val remoteMachineName: String? = null,
    val environmentLabel: String? = null,
    val syncStatus: ThreadSyncStatus = ThreadSyncStatus.READY,
    val contentKind: ThreadContentKind = ThreadContentKind.READY,
    val hasOneTapTerminal: Boolean = true,
) {
    /** Machine label shown in the fallback subtitle (RN `ThreadRouteScreen.tsx:618-620`). */
    val machineLabel: String?
        get() = remoteMachineName?.takeIf { it.isNotBlank() }
            ?: environmentLabel?.takeIf { it.isNotBlank() }

    companion object {
        /** RN `projectScriptMenuLabel` (`packages/shared/src/projectScripts.ts:104-111`). */
        fun projectScriptMenuLabel(
            name: String,
            runOnWorktreeCreate: Boolean = false,
            runOnSettle: Boolean = false,
            runAsCheck: Boolean = false,
        ): String {
            val roles = buildList {
                if (runOnWorktreeCreate) add("setup")
                if (runOnSettle) add("on settle")
                if (runAsCheck) add("check")
            }
            return if (roles.isEmpty()) name else "$name (${roles.joinToString(", ")})"
        }
    }
}

/**
 * Status label for a side chat's parent thread (RN `sideChatParentStatus`,
 * `apps/mobile/src/features/threads/sideChatMarker.ts:53-81`).
 */
internal fun sideChatParentStatusLabel(
    parent: ThreadSummary,
    metadata: ThreadListItemMetadata? = null,
): String {
    val status = metadata?.status ?: parent.threadStatus
    return when {
        status == ThreadListStatus.APPROVAL -> "Needs approval"
        status == ThreadListStatus.INPUT || status == ThreadListStatus.REQUEST -> "Needs input"
        status == ThreadListStatus.WAITING -> "Starting"
        status == ThreadListStatus.WORKING || metadata?.hasActiveRun == true || parent.isRunning -> "Working"
        status == ThreadListStatus.FAILED -> "Failed"
        else -> "Idle"
    }
}
