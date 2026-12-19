package si.goat.mobile.features.agentawareness

/**
 * Shared agent-awareness types. Behavior lives in [SubagentRoster], [CapsuleStopPolicy],
 * [ComposerTriggerDetector], [ComposerTriggerMenuLogic], and [AgentAwarenessRepository].
 *
 * Roster: packages/client-runtime/src/state/threadSubagents.ts:39-117.
 * Status sets: packages/client-runtime/src/state/subagentRuntime.ts:74-93.
 * Capsule: apps/mobile/src/features/threads/floating-working-status.ts:211-351,
 * floating-working-control.tsx:659-672, ThreadDetailScreen.tsx:828-847,
 * packages/client-runtime/src/state/threadExecution.ts:632-640 and 794-842,
 * packages/goat2-client/src/shared/orchestrationTiming.ts:51-69.
 * Triggers: apps/mobile/src/features/threads/composerTriggerParity.ts:1-784,
 * packages/goat2-client/src/shared/composerTrigger.ts:94-168,
 * packages/goat2-client/src/shared/searchRanking.ts:8-148.
 * Slash rows: apps/mobile/src/features/threads/use-composer-command-menu.ts:136-309.
 * Pull requests: apps/mobile/src/features/threads/use-composer-command-menu.ts:627-658 and 1075-1098.
 */
enum class SubagentStatus {
    PENDING,
    RUNNING,
    WAITING,
    IDLE,
    COMPLETED,
    FAILED,
    CANCELLED,
    INTERRUPTED,
    ;

    /** PENDING, RUNNING, WAITING. subagentRuntime.ts:81-93. */
    val isActive: Boolean
        get() = this == PENDING || this == RUNNING || this == WAITING

    /** COMPLETED, FAILED, CANCELLED, INTERRUPTED. subagentRuntime.ts:74-79. */
    val isTerminal: Boolean
        get() = this == COMPLETED || this == FAILED || this == CANCELLED || this == INTERRUPTED
}

data class TurnRun(
    val id: String,
    val ordinal: Int,
    val startedAtMs: Long?,
    val active: Boolean = false,
    val rolledBack: Boolean = false,
)

enum class SubagentOrigin {
    APP_OWNED,
    PROVIDER_NATIVE,
    UNKNOWN,
}

data class SubagentEntry(
    val id: String,
    val label: String,
    val runId: String?,
    val status: SubagentStatus,
    val startedAtMs: Long?,
    val updatedAtMs: Long,
    val workflow: String? = null,
    val childThreadId: String? = null,
    val completedAtMs: Long? = null,
    val prompt: String = "",
    val detail: String? = null,
    val modelLabel: String? = null,
    val providerName: String? = null,
    val effortLabel: String? = null,
    val branchName: String? = null,
    val folderName: String? = null,
    val memoryAccessLabel: String? = null,
    val origin: SubagentOrigin = SubagentOrigin.APP_OWNED,
    val driver: String? = null,
    val nativeTaskId: String? = null,
    val nativeTaskStrong: Boolean = false,
    val remoteHost: String? = null,
    val remoteEnvironmentId: String? = null,
    val remoteThreadId: String? = null,
)

data class ThreadTurnSubagents(
    val runId: String?,
    val turnActive: Boolean,
    val latestTurn: Boolean,
    val subagents: List<SubagentEntry>,
    val liveCount: Int,
    val settledCount: Int,
)

data class SubagentPillSegment(
    val label: String,
    val accessibilityLabel: String,
)


enum class CapsuleStopKind { BACKGROUND_STOP, FORCE_STOP }

data class CapsuleStopAction(
    val kind: CapsuleStopKind,
    val label: String,
    val accessibilityLabel: String,
    val enabled: Boolean,
    val runId: String? = null,
)

data class BackgroundTask(
    val id: String,
    val label: String,
    val kind: String,
    val childThreadId: String?,
    val waiting: Boolean = false,
)

data class RunStopState(
    val runId: String?,
    val unresponsive: Boolean,
    val forceStopSupported: Boolean,
    val canForceStop: Boolean = true,
    val forceStopping: Boolean = false,
)

data class StopOutcome(
    val threadId: String,
    val label: String,
    val success: Boolean,
    val detail: String? = null,
    val interrupted: Boolean = false,
)


enum class ComposerTriggerKind { PATH, PULL_REQUEST, SLASH_COMMAND, SKILL }

data class ComposerTrigger(
    val kind: ComposerTriggerKind,
    val query: String,
    val rangeStart: Int,
    val rangeEnd: Int,
)

enum class MentionKind(val prior: Int, val sectionLabel: String) {
    CAPABILITY(7, "Capabilities"),
    SKILL(6, "Skills"),
    APP(4, "Apps"),
    THREAD(3, "Threads"),
    FILE(2, "Files & folders"),
    MODEL(1, "Models"),
}

data class MentionQuery(val kind: MentionKind?, val text: String)

data class TriggerCandidate(
    val id: String,
    val kind: MentionKind,
    val title: String,
    val description: String? = null,
    val insertText: String,
    val sortKey: String = title,
    val aliases: List<String> = emptyList(),
    val recencyMs: Long? = null,
    val frecency: Double = 0.0,
)

/**
 * One pull request offered for a '#' trigger.
 * apps/mobile/src/features/threads/use-composer-command-menu.ts:640-658 carries state and draft status.
 * apps/mobile/src/lib/composerContext.ts:123-157 keeps the source URL and both branches.
 */
data class PullRequestCandidate(
    val id: String,
    val number: Int,
    val title: String,
    val description: String,
    val url: String,
    val headBranch: String,
    val baseBranch: String,
    val state: String,
    val isDraft: Boolean,
) {
    init { requirePullRequestState(state) }
}

/** packages/contracts/src/composerContext.ts:82-90. */
internal fun requirePullRequestState(state: String) {
    require(state == "open" || state == "closed" || state == "merged")
}


enum class ComposerTriggerAction {
    OPEN_MODEL_PICKER,
    OPEN_STATUS,
    OPEN_BOARD,
    SET_PLAN_MODE,
    SET_DEFAULT_MODE,
    FORK,
    CLEAR,
}

data class TriggerMenuRow(
    val id: String,
    val title: String,
    val description: String?,
    val insertText: String,
    val action: ComposerTriggerAction? = null,
    val keepsMenuOpen: Boolean = false,
    val pullRequest: PullRequestCandidate? = null,
)

data class TriggerMenuSection(val label: String, val rows: List<TriggerMenuRow>)

data class ProviderSlashCommand(val name: String, val description: String)

data class SlashCommandContext(
    val atMessageStart: Boolean,
    val offersBoard: Boolean = false,
    val offersPlanMode: Boolean = false,
    val offersFork: Boolean = false,
    val offersClear: Boolean = false,
    val offersSideChat: Boolean = false,
    val providerCommands: List<ProviderSlashCommand> = emptyList(),
    val hasThread: Boolean = true,
    val hasCompactableConversation: Boolean = false,
    val offersUsageLimits: Boolean = false,
    val reservesFork: Boolean = offersFork,
    val providerDriver: String? = null,
)
