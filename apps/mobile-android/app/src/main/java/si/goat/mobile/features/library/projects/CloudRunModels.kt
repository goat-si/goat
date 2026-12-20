package si.goat.mobile.features.library.projects

import kotlin.math.roundToLong

/**
 * Cloud account, cloud-run status, project removal, QR approval and the incoming share inbox.
 *
 * React Native is the source of truth. Apple sign-in is omitted because the Android card returns null
 * for it (apps/mobile/src/features/connection/MobileAccountSignInCard.tsx).
 */

enum class CloudRunPhase { RUNNING, SUCCEEDED, FAILED, CANCELLED, UNKNOWN }

enum class CloudRunStageStatus { PENDING, RUNNING, DONE, FAILED, SKIPPED }

data class CloudRunStage(
    val id: String,
    val label: String,
    val status: CloudRunStageStatus,
    val detail: String? = null,
)

/**
 * apps/mobile/src/features/threads/ThreadRouteScreen.tsx:1066-1095.
 * The repository keeps the original run's retry payload (cloudTask.ts:346-359) and reports
 * its presence, thread operation scope, and cloudRetryAllowed for that run's provider
 * (packages/client-runtime/src/state/cloudTask.ts:440-453), including its follow-up rules.
 */
data class CloudRunCard(
    val provider: String,
    val phase: CloudRunPhase,
    val title: String,
    val message: String?,
    val stages: List<CloudRunStage>,
    val startedAtMs: Long?,
    val endedAtMs: Long?,
    val taskUrl: String?,
    val prUrl: String?,
    val hasRetryMetadata: Boolean = false,
    val canOperate: Boolean = false,
    val retryAllowed: Boolean = false,
) {
    val canRetry: Boolean
        get() = hasRetryMetadata && canOperate && retryAllowed &&
            (phase == CloudRunPhase.FAILED || phase == CloudRunPhase.CANCELLED)
}

enum class CloudRunActionKind { RETRY, OPEN_PULL_REQUEST, OPEN_TASK }

data class CloudRunAction(
    val kind: CloudRunActionKind,
    val label: String,
    val url: String?,
)

/**
 * Copy and timing for the cloud run card.
 * Headline and result labels: packages/client-runtime/src/state/cloudTask.ts:160-186.
 * Duration: packages/goat2-client/src/shared/orchestrationTiming.ts:51-69.
 * Card lines and actions: apps/mobile/src/features/threads/CloudTaskStatus.tsx:16-34.
 */
object CloudRunPresenter {
    fun headline(provider: String, phase: CloudRunPhase): String = when (phase) {
        CloudRunPhase.RUNNING -> provider + " is working"
        CloudRunPhase.SUCCEEDED -> provider + " finished"
        CloudRunPhase.FAILED -> provider + " stopped with an error"
        CloudRunPhase.CANCELLED -> provider + " run cancelled"
        CloudRunPhase.UNKNOWN -> provider + " status unknown"
    }

    fun resultStageLabel(phase: CloudRunPhase, hasPullRequest: Boolean): String = when (phase) {
        CloudRunPhase.SUCCEEDED -> if (hasPullRequest) "Pull request ready" else "Finished"
        CloudRunPhase.FAILED -> "Stopped with an error"
        CloudRunPhase.CANCELLED -> "Cancelled"
        CloudRunPhase.UNKNOWN -> "Outcome unknown"
        CloudRunPhase.RUNNING -> "Return result"
    }

    fun titleLine(card: CloudRunCard): String {
        val started = card.startedAtMs
        val ended = card.endedAtMs
        if (started == null || ended == null) return card.title
        val total = (ended - started).coerceAtLeast(0L)
        return card.title + " \u00B7 " + formatDuration(total)
    }

    fun currentStageLine(card: CloudRunCard): String? {
        val current = card.stages.firstOrNull { it.status == CloudRunStageStatus.RUNNING } ?: return null
        val detail = current.detail
        return if (detail.isNullOrBlank()) current.label else current.label + " \u00B7 " + detail
    }

    fun actions(card: CloudRunCard, canRetry: Boolean): List<CloudRunAction> {
        val actions = mutableListOf<CloudRunAction>()
        if (canRetry) actions += CloudRunAction(CloudRunActionKind.RETRY, "Retry", null)
        val pullRequest = card.prUrl
        if (!pullRequest.isNullOrBlank()) {
            actions += CloudRunAction(CloudRunActionKind.OPEN_PULL_REQUEST, "Open pull request", pullRequest)
        }
        val task = card.taskUrl
        if (!task.isNullOrBlank()) {
            actions += CloudRunAction(CloudRunActionKind.OPEN_TASK, "Open in " + card.provider, task)
        }
        return actions
    }

    /** 1:1 with orchestrationTiming.formatDuration, including the post-rounding unit choice. */
    fun formatDuration(ms: Long): String {
        if (ms < 0L) return "0ms"
        if (ms < 1_000L) return maxOf(1L, ms.toDouble().roundToLong()).toString() + "ms"
        if (ms < 10_000L) {
            val tenths = (ms / 100.0).roundToLong()
            if (tenths >= 100L) return "10s"
            return (tenths / 10L).toString() + "." + (tenths % 10L).toString() + "s"
        }
        val totalSeconds = (ms / 1_000.0).roundToLong()
        if (totalSeconds < 60L) return totalSeconds.toString() + "s"
        val hours = totalSeconds / 3_600L
        val minutes = (totalSeconds % 3_600L) / 60L
        val seconds = totalSeconds % 60L
        val parts = mutableListOf<String>()
        if (hours > 0L) parts += hours.toString() + "h"
        if (minutes > 0L) parts += minutes.toString() + "m"
        if (seconds > 0L || minutes > 0L) parts += seconds.toString() + "s"
        return parts.joinToString(" ")
    }
}
