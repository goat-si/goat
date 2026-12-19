package si.goat.mobile.features.agentawareness

enum class SubagentRowTone {
    WORKING,
    COMPLETED,
    FAILED,
    STOPPED,
}

data class SubagentOpenTarget(
    val environmentId: String,
    val threadId: String,
)

enum class SubagentStopKind {
    SUBAGENT,
    WORKFLOW,
}

data class SubagentStopTarget(
    val kind: SubagentStopKind,
    val threadId: String,
    val subagentId: String,
)

/**
 * Presentation and stop-target logic for [ThreadAgentsSheet].
 * RN truth:
 * - apps/mobile/src/features/threads/threadAgentsPresentation.ts:25-120,217-262
 * - apps/mobile/src/features/threads/ThreadAgentsSheet.tsx:62-291
 * - apps/mobile/src/features/threads/SubagentStopButton.tsx:18-70
 * - packages/client-runtime/src/state/subagentDisplay.ts:44-51,134-137
 */
object ThreadAgentsPresentation {
    private val subagentPrefix = Regex("^Subagent:\\s*", RegexOption.IGNORE_CASE)
    private val childEndedNoise = Regex("^Child task ended with status\\b", RegexOption.IGNORE_CASE)

    fun rowTitle(subagent: SubagentEntry): String {
        val trimmedLabel = subagent.label.trim()
        if (trimmedLabel.isNotEmpty()) {
            return trimmedLabel.replace(subagentPrefix, "").ifBlank { trimmedLabel }
        }
        val trimmedPrompt = subagent.prompt.trim()
        if (trimmedPrompt.isNotEmpty()) {
            val firstLine = trimmedPrompt.lineSequence().firstOrNull()?.trim().orEmpty()
            if (firstLine.isNotEmpty()) {
                return if (firstLine.length > 80) firstLine.take(79).trimEnd() + "…" else firstLine
            }
        }
        return "Subagent"
    }

    fun rowTone(status: SubagentStatus): SubagentRowTone = when {
        status.isActive -> SubagentRowTone.WORKING
        status == SubagentStatus.COMPLETED -> SubagentRowTone.COMPLETED
        status == SubagentStatus.FAILED -> SubagentRowTone.FAILED
        else -> SubagentRowTone.STOPPED
    }

    fun statusLabel(status: SubagentStatus): String = when (status) {
        SubagentStatus.PENDING, SubagentStatus.RUNNING -> "Working"
        SubagentStatus.WAITING -> "Waiting"
        SubagentStatus.IDLE -> "Idle"
        SubagentStatus.COMPLETED -> "Completed"
        SubagentStatus.FAILED -> "Failed"
        SubagentStatus.CANCELLED -> "Cancelled"
        SubagentStatus.INTERRUPTED -> "Interrupted"
    }

    fun detailPreview(detail: String?): String? {
        val trimmed = detail?.trim().orEmpty()
        if (trimmed.isEmpty() || childEndedNoise.containsMatchIn(trimmed)) return null
        return if (trimmed.length > 280) trimmed.take(279).trimEnd() + "…" else trimmed
    }

    fun elapsedLabel(subagent: SubagentEntry, nowMs: Long): String? {
        val started = subagent.startedAtMs ?: return null
        val end = if (subagent.status.isActive) nowMs else (subagent.completedAtMs ?: subagent.updatedAtMs)
        val elapsed = end - started
        return if (elapsed > 0L) CapsuleStopPolicy.formatDuration(elapsed) else null
    }

    /** threadAgentsPresentation.ts:106-120. */
    fun resolveOpenTarget(subagent: SubagentEntry, environmentId: String): SubagentOpenTarget? {
        if (subagent.remoteHost != null) {
            val remoteEnv = subagent.remoteEnvironmentId ?: return null
            val remoteThread = subagent.remoteThreadId ?: return null
            return SubagentOpenTarget(remoteEnv, remoteThread)
        }
        val childId = subagent.childThreadId ?: return null
        return SubagentOpenTarget(environmentId, childId)
    }

    /** threadAgentsPresentation.ts:217-262. */
    fun resolveStopTarget(
        subagent: SubagentEntry,
        parentThreadId: String,
        canOperate: Boolean,
    ): SubagentStopTarget? {
        if (!canOperate || !subagent.status.isActive) return null
        if (subagent.workflow != null) {
            return if (
                subagent.status == SubagentStatus.RUNNING &&
                subagent.origin == SubagentOrigin.PROVIDER_NATIVE &&
                subagent.driver == "claudeAgent" &&
                !subagent.nativeTaskId.isNullOrBlank()
            ) {
                SubagentStopTarget(SubagentStopKind.WORKFLOW, parentThreadId, subagent.id)
            } else {
                null
            }
        }
        if (subagent.origin == SubagentOrigin.APP_OWNED && subagent.childThreadId != null) {
            return SubagentStopTarget(SubagentStopKind.SUBAGENT, parentThreadId, subagent.id)
        }
        if (
            subagent.origin == SubagentOrigin.PROVIDER_NATIVE &&
            subagent.driver == "claudeAgent" &&
            subagent.runId != null &&
            subagent.nativeTaskStrong &&
            !subagent.nativeTaskId.isNullOrBlank()
        ) {
            return SubagentStopTarget(SubagentStopKind.SUBAGENT, parentThreadId, subagent.id)
        }
        return null
    }

    fun stopConfirmTitle(kind: SubagentStopKind): String =
        if (kind == SubagentStopKind.WORKFLOW) "Stop workflow?" else "Stop agent?"

    fun stopConfirmMessage(kind: SubagentStopKind, label: String): String =
        if (kind == SubagentStopKind.WORKFLOW) {
            "Every running agent in $label stops."
        } else {
            "Stop $label?"
        }

    fun stopErrorTitle(kind: SubagentStopKind): String =
        if (kind == SubagentStopKind.WORKFLOW) "Could not stop workflow" else "Could not stop agent"
}
