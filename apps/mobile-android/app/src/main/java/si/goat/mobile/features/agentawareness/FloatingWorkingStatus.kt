package si.goat.mobile.features.agentawareness

import java.util.Locale
import kotlin.math.roundToLong
import si.goat.mobile.core.ForceStopOutcome
import si.goat.mobile.core.ForceStopResult
import si.goat.mobile.core.ThreadAgentAwarenessSnapshot

/**
 * Icon for background status in the floating capsule.
 * RN truth: apps/mobile/src/features/threads/floating-working-status.ts:48-54,252-258.
 */
enum class BackgroundStatusIcon {
    HOURGLASS,
    EYE,
    TERMINAL,
}

/**
 * Environment connection phase feeding `connectionFloatingStatus`.
 * RN truth: apps/mobile/src/features/threads/connection-floating-status.ts:1-40.
 */
enum class ConnectionPhase {
    CONNECTING,
    RECONNECTING,
    OFFLINE,
    UNSUPPORTED,
    ERROR,
    AVAILABLE,
    CONNECTED,
}

/**
 * Provider goal status feeding `presentProviderGoal` / `goalFloatingStatus`.
 * RN truth: packages/client-runtime/src/state/threadExecution.ts:850-857.
 */
enum class ProviderGoalStatus {
    ACTIVE,
    PAUSED,
    BLOCKED,
    USAGE_LIMITED,
    BUDGET_LIMITED,
    COMPLETE,
}

/**
 * Snapshot of a thread's active provider goal.
 * RN truth: packages/client-runtime/src/state/threadExecution.ts:866-890.
 */
data class ProviderGoalSnapshot(
    val status: ProviderGoalStatus,
    val objective: String,
    val tokensUsed: Long? = null,
    val tokenBudget: Long? = null,
    val timeUsedSeconds: Long? = null,
    val checks: Int? = null,
)

/**
 * Snapshot of a Codex turn holding the newest message.
 * RN truth: packages/client-runtime/src/state/threadExecution.ts:658-665,
 * apps/mobile/src/features/threads/floating-working-status.ts:105-126.
 */
data class RunStartHold(
    val runId: String,
    val reason: String,
    val nativeTurnId: String? = null,
    val title: String,
    val description: String,
)

/**
 * Outcome of stopping a held Codex turn.
 * RN truth: apps/mobile/src/features/threads/floating-working-status.ts:90-103.
 */
enum class StopHeldTurnOutcome {
    STOPPING,
    NONE,
    STOPPED,
}

/**
 * Child thread waiting on an approval or user-input prompt.
 * RN truth: packages/client-runtime/src/state/threadShell.ts:105-113,
 * apps/mobile/src/features/threads/ThreadDetailScreen.tsx:866-878.
 */
data class ChildThreadInputNotice(
    val threadId: String,
    val title: String,
    val hasPendingApprovals: Boolean,
)

/**
 * Summary of Pi extension statuses for the capsule status or companion segment.
 * RN truth: apps/mobile/src/features/threads/floating-working-status.ts:142-157.
 */
data class ExtensionStatusSummary(
    val label: String,
    val fullText: String,
)

/**
 * All 10 floating working capsule status kinds.
 * RN truth: apps/mobile/src/features/threads/floating-working-status.ts:38-70.
 */
sealed interface FloatingWorkingStatus {
    data class Working(val startedAtMs: Long) : FloatingWorkingStatus

    data object Compacting : FloatingWorkingStatus

    data class ChildInput(
        val label: String,
        val accessibilityLabel: String,
        val childThreadId: String,
    ) : FloatingWorkingStatus

    data class Background(
        val label: String,
        val icon: BackgroundStatusIcon,
        val accessibilityLabel: String,
        val action: CapsuleStopAction?,
    ) : FloatingWorkingStatus

    data class Stop(
        val label: String,
        val unresponsive: Boolean,
        val action: CapsuleStopAction?,
    ) : FloatingWorkingStatus

    data class Goal(
        val label: String,
        val accessibilityLabel: String,
    ) : FloatingWorkingStatus

    data class Extension(
        val label: String,
        val fullText: String,
    ) : FloatingWorkingStatus

    data class Preparing(
        val label: String = "Starting…",
    ) : FloatingWorkingStatus

    data class Held(
        val label: String,
        val accessibilityLabel: String,
        val description: String,
        val canStopHeldTurn: Boolean = false,
        val nativeTurnId: String? = null,
    ) : FloatingWorkingStatus

    data class Connection(
        val label: String,
    ) : FloatingWorkingStatus
}

/**
 * Producers and precedence for [FloatingWorkingStatus] and force-stop alerts.
 * RN truth:
 * - apps/mobile/src/features/threads/floating-working-status.ts:38-273,440-516
 * - apps/mobile/src/features/threads/connection-floating-status.ts:9-40
 * - apps/mobile/src/features/threads/turn-settle.ts:6-13
 * - apps/mobile/src/features/threads/ThreadDetailScreen.tsx:624-638,814-912
 * - packages/client-runtime/src/state/threadExecution.ts:655-656,792-890
 * - packages/client-runtime/src/state/threadShell.ts:105-113
 */
object FloatingWorkingStatusProducer {
    /** packages/client-runtime/src/state/threadExecution.ts:655-656. */
    const val HELD_TURN_STOP_NOTE =
        "Stopping it also pauses this thread's Codex goal, so Codex starts no more goal turns until you resume the goal."

    /** apps/mobile/src/features/threads/connection-floating-status.ts:9-40. */
    fun connectionFloatingStatus(
        connectionState: ConnectionPhase,
        environmentLabel: String? = null,
        connectionError: String? = null,
    ): FloatingWorkingStatus.Connection? {
        val env = environmentLabel ?: "Environment"
        return when (connectionState) {
            ConnectionPhase.CONNECTING,
            ConnectionPhase.RECONNECTING,
            ConnectionPhase.CONNECTED,
            -> null
            ConnectionPhase.OFFLINE -> FloatingWorkingStatus.Connection("You are offline")
            ConnectionPhase.UNSUPPORTED -> FloatingWorkingStatus.Connection("Client not supported")
            ConnectionPhase.ERROR -> FloatingWorkingStatus.Connection(
                if (!connectionError.isNullOrBlank()) {
                    "Failed to connect to $env: $connectionError"
                } else {
                    "Failed to connect to $env"
                },
            )
            ConnectionPhase.AVAILABLE -> FloatingWorkingStatus.Connection("$env is not connected")
        }
    }

    /** apps/mobile/src/features/threads/turn-settle.ts:6-13. */
    fun workingFloatingStatus(
        startedAtMs: Long?,
        turnEnded: Boolean = false,
    ): FloatingWorkingStatus.Working? =
        if (startedAtMs == null || turnEnded) null else FloatingWorkingStatus.Working(startedAtMs)

    /** apps/mobile/src/features/threads/floating-working-status.ts:40. */
    fun compactingFloatingStatus(isCompacting: Boolean): FloatingWorkingStatus.Compacting? =
        if (isCompacting) FloatingWorkingStatus.Compacting else null

    /**
     * apps/mobile/src/features/threads/floating-working-status.ts:129-140,
     * packages/client-runtime/src/state/threadExecution.ts:850-890.
     */
    fun goalFloatingStatus(
        goal: ProviderGoalSnapshot,
        working: Boolean = false,
    ): FloatingWorkingStatus.Goal {
        val title = if (goal.status == ProviderGoalStatus.ACTIVE && !working) {
            "Goal set"
        } else {
            when (goal.status) {
                ProviderGoalStatus.ACTIVE -> "Pursuing goal"
                ProviderGoalStatus.PAUSED -> "Goal paused"
                ProviderGoalStatus.BLOCKED -> "Goal blocked"
                ProviderGoalStatus.USAGE_LIMITED -> "Goal hit a usage limit"
                ProviderGoalStatus.BUDGET_LIMITED -> "Goal reached its token budget"
                ProviderGoalStatus.COMPLETE -> "Goal complete"
            }
        }
        val usageParts = ArrayList<String>(3)
        val tokensUsed = goal.tokensUsed
        if (tokensUsed != null && tokensUsed > 0L) {
            val budget = goal.tokenBudget
            usageParts += if (budget == null) {
                "${formatGoalTokens(tokensUsed)} tokens"
            } else {
                "${formatGoalTokens(tokensUsed)} / ${formatGoalTokens(budget)} tokens"
            }
        }
        val timeSeconds = goal.timeUsedSeconds
        if (timeSeconds != null && timeSeconds >= 60L) {
            usageParts += CapsuleStopPolicy.formatDuration(timeSeconds * 1_000L)
        }
        val checks = goal.checks
        if (checks != null && checks > 0) {
            usageParts += "$checks ${if (checks == 1) "check" else "checks"}"
        }
        val usage = if (usageParts.isEmpty()) null else usageParts.joinToString(" · ")
        val label = if (usage == null) title else "$title · $usage"
        return FloatingWorkingStatus.Goal(
            label = label,
            accessibilityLabel = "$label: ${goal.objective}",
        )
    }

    /** apps/mobile/src/features/threads/floating-working-status.ts:142-149. */
    fun piExtensionStatus(statuses: List<String>): ExtensionStatusSummary? {
        val nonEmpty = statuses.filter { it.isNotBlank() }
        if (nonEmpty.isEmpty()) return null
        return ExtensionStatusSummary(
            label = "Pi · ${nonEmpty.joinToString(" · ")}",
            fullText = nonEmpty.joinToString("\n\n"),
        )
    }

    /** apps/mobile/src/features/threads/floating-working-status.ts:150-157. */
    fun piExtensionForControl(
        status: FloatingWorkingStatus?,
        extension: ExtensionStatusSummary?,
    ): ExtensionStatusSummary? = when (status) {
        is FloatingWorkingStatus.Working,
        is FloatingWorkingStatus.Compacting,
        is FloatingWorkingStatus.Goal,
        is FloatingWorkingStatus.Background,
        -> extension
        else -> null
    }

    /** packages/client-runtime/src/state/threadShell.ts:105-113. */
    fun childThreadInputsTitle(children: List<ChildThreadInputNotice>): String {
        val approvals = children.count { it.hasPendingApprovals }
        val need = when {
            approvals == 0 -> "input"
            approvals == children.size -> "approval"
            else -> "you"
        }
        return if (children.size == 1) {
            "Subagent needs $need"
        } else {
            "${children.size} subagents need $need"
        }
    }

    /** apps/mobile/src/features/threads/ThreadDetailScreen.tsx:866-878. */
    fun childInputFloatingStatus(children: List<ChildThreadInputNotice>): FloatingWorkingStatus.ChildInput? {
        val first = children.firstOrNull() ?: return null
        return FloatingWorkingStatus.ChildInput(
            label = childThreadInputsTitle(children),
            accessibilityLabel = if (first.hasPendingApprovals) {
                "Open approval from ${first.title}"
            } else {
                "Open question from ${first.title}"
            },
            childThreadId = first.threadId,
        )
    }

    /** apps/mobile/src/features/threads/floating-working-status.ts:105-126. */
    fun heldFloatingStatus(
        hold: RunStartHold?,
        canStopHeldTurn: Boolean = false,
    ): FloatingWorkingStatus.Held? {
        if (hold == null) return null
        return FloatingWorkingStatus.Held(
            label = hold.title,
            accessibilityLabel = "${hold.title}. ${hold.description}",
            description = hold.description,
            canStopHeldTurn = canStopHeldTurn && hold.reason == "unowned_turn" && !hold.nativeTurnId.isNullOrBlank(),
            nativeTurnId = hold.nativeTurnId,
        )
    }

    /** apps/mobile/src/features/threads/ThreadDetailScreen.tsx:859-862. */
    fun preparingFloatingStatus(label: String = "Starting…"): FloatingWorkingStatus.Preparing =
        FloatingWorkingStatus.Preparing(label)

    /** apps/mobile/src/features/threads/ThreadDetailScreen.tsx:825-854. */
    fun stopFloatingStatus(
        runStop: RunStopState?,
        canOperate: Boolean,
        stopping: Boolean,
        forceStoppingId: String? = null,
    ): FloatingWorkingStatus.Stop? {
        if (runStop == null) return null
        val effectiveStop = if (forceStoppingId != null && runStop.runId == forceStoppingId) {
            runStop.copy(forceStopping = true)
        } else {
            runStop
        }
        val action = CapsuleStopPolicy.resolve(
            runStop = effectiveStop,
            background = emptyList(),
            stopping = stopping,
            canOperate = canOperate,
            working = false,
        )
        return FloatingWorkingStatus.Stop(
            label = if (effectiveStop.unresponsive) "Not responding to Stop" else "Stopping…",
            unresponsive = effectiveStop.unresponsive,
            action = action,
        )
    }

    /** apps/mobile/src/features/threads/floating-working-status.ts:211-273. */
    fun backgroundFloatingStatus(
        tasks: List<BackgroundTask>,
        waiting: Boolean,
        canOperate: Boolean,
        stopping: Boolean,
    ): FloatingWorkingStatus.Background? {
        if (tasks.isEmpty()) return null
        val presentation = CapsuleStopPolicy.presentBackground(tasks, waiting)
        val primary = CapsuleStopPolicy.primaryBackgroundTask(presentation.items)
        val icon = when {
            primary != null && CapsuleStopPolicy.isPullRequestWatchTaskId(primary.id) -> BackgroundStatusIcon.EYE
            presentation.waiting -> BackgroundStatusIcon.HOURGLASS
            else -> BackgroundStatusIcon.TERMINAL
        }
        val label = CapsuleStopPolicy.backgroundLabel(presentation.items, presentation.waiting)
        val accessibilityLabel = "${presentation.title}: ${presentation.items.joinToString(", ") { it.label }}"
        val action = CapsuleStopPolicy.resolve(
            runStop = null,
            background = tasks,
            stopping = stopping,
            canOperate = canOperate,
            working = false,
        )
        return FloatingWorkingStatus.Background(
            label = label,
            icon = icon,
            accessibilityLabel = accessibilityLabel,
            action = action,
        )
    }

    /**
     * Resolves the winning [FloatingWorkingStatus] from a [ThreadAgentAwarenessSnapshot] using RN precedence.
     * RN truth: ThreadDetailScreen.tsx:814-912, floating-working-status.ts:470-516.
     */
    fun resolve(
        snapshot: ThreadAgentAwarenessSnapshot,
        nowMs: Long,
        stopping: Boolean,
        forceStoppingId: String? = null,
        hasPendingApprovalOrInput: Boolean = false,
    ): FloatingWorkingStatus? {
        connectionFloatingStatus(
            connectionState = snapshot.connectionState,
            environmentLabel = snapshot.environmentLabel,
            connectionError = snapshot.connectionError,
        )?.let { return it }

        stopFloatingStatus(
            runStop = snapshot.runStop,
            canOperate = snapshot.canOperate,
            stopping = stopping,
            forceStoppingId = forceStoppingId,
        )?.let { return it }

        if (hasPendingApprovalOrInput) return null

        heldFloatingStatus(snapshot.startHold, snapshot.canStopHeldTurn)?.let { return it }

        snapshot.preparingLabel?.takeIf { it.isNotBlank() }?.let {
            return preparingFloatingStatus(it)
        }

        childInputFloatingStatus(snapshot.childInputs)?.let { return it }

        val activeRun = snapshot.runs.lastOrNull { it.active && !it.rolledBack }
        val baseStatus: FloatingWorkingStatus? = when {
            snapshot.compacting -> FloatingWorkingStatus.Compacting
            activeRun != null -> FloatingWorkingStatus.Working(activeRun.startedAtMs ?: nowMs)
            snapshot.goal != null -> goalFloatingStatus(snapshot.goal, working = false)
            else -> piExtensionStatus(snapshot.extensionStatuses)?.let {
                FloatingWorkingStatus.Extension(it.label, it.fullText)
            }
        }

        val canPreemptBase = baseStatus == null || baseStatus is FloatingWorkingStatus.Extension
        if (canPreemptBase && snapshot.backgroundTasks.isNotEmpty()) {
            val waiting = snapshot.backgroundTasks.any { task ->
                task.waiting || task.kind == "subagent" || task.kind == "background_task"
            }
            return backgroundFloatingStatus(
                tasks = snapshot.backgroundTasks,
                waiting = waiting,
                canOperate = snapshot.canOperate,
                stopping = stopping,
            )
        }
        return baseStatus
    }

    /**
     * Maps RN `forceStopThread` outcome into its post-stop alert (null for `stopped`).
     * RN truth: apps/mobile/src/features/threads/ThreadDetailScreen.tsx:624-638.
     */
    fun forceStopAlert(result: ForceStopResult): AgentAlert? = when (result.outcome) {
        ForceStopOutcome.STOPPED -> null
        ForceStopOutcome.RELEASING -> AgentAlert(
            title = "Turn stopped; the agent is still shutting down",
        )
        ForceStopOutcome.SHARED -> {
            val others = result.sharedCount
            val message = when (others) {
                0 -> "Newer work is using it."
                1 -> "It is shared with 1 working thread. Stop that thread to free it."
                else -> "It is shared with $others working threads. Stop those to free it."
            }
            AgentAlert(
                title = "Turn stopped; the agent process kept running",
                message = message,
            )
        }
    }

    /**
     * Maps RN `stopHeldTurn` outcome into its alert (null for stopped).
     * RN truth: apps/mobile/src/features/threads/floating-working-status.ts:99-102.
     */
    fun heldTurnStopAlert(outcome: StopHeldTurnOutcome): AgentAlert? = when (outcome) {
        StopHeldTurnOutcome.STOPPING -> AgentAlert(
            title = "Codex is stopping the turn",
            message = "Your message starts once it ends.",
        )
        StopHeldTurnOutcome.NONE -> AgentAlert(
            title = "That Codex turn no longer holds this thread",
        )
        StopHeldTurnOutcome.STOPPED -> null
    }

    fun displayLabel(status: FloatingWorkingStatus, nowMs: Long): String = when (status) {
        is FloatingWorkingStatus.Working -> CapsuleStopPolicy.workingLabel(status.startedAtMs, nowMs)
        FloatingWorkingStatus.Compacting -> "Compacting…"
        is FloatingWorkingStatus.ChildInput -> status.label
        is FloatingWorkingStatus.Background -> status.label
        is FloatingWorkingStatus.Stop -> status.label
        is FloatingWorkingStatus.Goal -> status.label
        is FloatingWorkingStatus.Extension -> status.label
        is FloatingWorkingStatus.Preparing -> status.label
        is FloatingWorkingStatus.Held -> status.label
        is FloatingWorkingStatus.Connection -> status.label
    }

    private fun formatGoalTokens(tokens: Long): String {
        if (tokens < 1_000L) return "$tokens"
        val thousands = (tokens / 1_000.0).roundToLong()
        if (thousands < 1_000L) return "${thousands}k"
        val millions = String.format(Locale.US, "%.1f", tokens / 1_000_000.0).removeSuffix(".0")
        return "${millions}m"
    }
}
