package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.l10n.describedAs
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** Step execution state matching RN `packages/client-runtime/src/goatBot/activitySteps.ts:72-80`. */
enum class GoatBotActivityStepState {
    RUNNING,
    DONE,
    FAILED,
}

data class GoatBotActivityStep(
    val id: String,
    val runId: String?,
    val atMillis: Long,
    val label: String,
    val state: GoatBotActivityStepState,
)

data class GoatBotActivityLine(
    val key: String,
    val summary: String,
    val failedCount: Int,
    val live: Boolean,
    val steps: List<GoatBotActivityStep>,
    val earlier: Boolean = false,
)

sealed interface GoatBotActivityMark {
    data class Steps(val line: GoatBotActivityLine) : GoatBotActivityMark
    data class Elsewhere(val host: String?) : GoatBotActivityMark
}

data class GoatBotActivityPlacement(
    val beforeRow: Map<String, GoatBotActivityMark> = emptyMap(),
    val trailing: GoatBotActivityMark? = null,
    val foldedWorkLogIds: Set<String> = emptySet(),
) {
    companion object {
        val EMPTY = GoatBotActivityPlacement()
    }
}

/**
 * Bounded per-conversation open-state tracker matching RN `useGoatBotActivityMarks.ts`
 * (max 50 open step keys per conversation across at most 5 conversations; collapsed by default).
 */
@Stable
class GoatBotStepsOpenState {
    private val byConversation = LinkedHashMap<String, LinkedHashSet<String>>()
    var version by mutableIntStateOf(0)
        private set

    fun isOpen(conversationKey: String, lineKey: String): Boolean {
        @Suppress("UNUSED_VARIABLE")
        val observed = version
        return byConversation[conversationKey]?.contains(lineKey) == true
    }

    fun toggle(conversationKey: String, lineKey: String): Boolean {
        val existing = byConversation.remove(conversationKey) ?: LinkedHashSet()
        val nowOpen = if (existing.remove(lineKey)) {
            false
        } else {
            existing.add(lineKey)
            while (existing.size > MAX_OPEN_KEYS) {
                val oldest = existing.first()
                existing.remove(oldest)
            }
            true
        }
        if (existing.isNotEmpty()) {
            byConversation[conversationKey] = existing
            while (byConversation.size > MAX_CONVERSATIONS) {
                val oldestConv = byConversation.keys.first()
                byConversation.remove(oldestConv)
            }
        }
        version += 1
        return nowOpen
    }

    fun openCount(conversationKey: String): Int = byConversation[conversationKey]?.size ?: 0

    fun conversationCount(): Int = byConversation.size

    companion object {
        const val MAX_OPEN_KEYS: Int = 50
        const val MAX_CONVERSATIONS: Int = 5
    }
}

/**
 * Computes collapsible activity step marks above bot replies (`beforeRow`) and trailing live
 * steps (`trailing`) strictly for dedicated Task / Work detail inspection (`taskId != null || isTaskView`).
 * Main Bot Chat and Member Bot Chat follow RN/Desktop D3 Clean View and always return [GoatBotActivityPlacement.EMPTY].
 */
fun computeGoatBotActivityPlacement(
    entries: List<GoatBotEntry>,
    activeRunRunning: Boolean = false,
    earlierBeforeEntryIds: Set<String> = emptySet(),
    elsewhereByEntryId: Map<String, String?> = emptyMap(),
    trailingElsewhereHost: String? = null,
    taskId: String? = null,
    isTaskView: Boolean = false,
): GoatBotActivityPlacement {
    if (!isTaskView && taskId.isNullOrBlank()) {
        return GoatBotActivityPlacement.EMPTY
    }
    if (entries.isEmpty() && elsewhereByEntryId.isEmpty() && trailingElsewhereHost == null) {
        return GoatBotActivityPlacement.EMPTY
    }
    val ordered = entries.sortedBy { it.createdAtMillis }
    val beforeRow = LinkedHashMap<String, GoatBotActivityMark>()
    val foldedIds = HashSet<String>()
    val pendingSteps = ArrayList<GoatBotActivityStep>()

    fun buildLine(steps: List<GoatBotActivityStep>, openingId: String, live: Boolean, earlier: Boolean): GoatBotActivityLine {
        val sorted = steps.sortedWith(compareBy<GoatBotActivityStep> { it.atMillis }.thenBy { it.id })
        val countSummary = when (sorted.size) {
            0 -> ""
            1 -> "1 step"
            else -> "${sorted.size} steps"
        }
        val summary = when {
            !earlier -> countSummary
            countSummary.isEmpty() -> "Earlier work"
            else -> "$countSummary, plus earlier work"
        }
        return GoatBotActivityLine(
            key = "activity:${sorted.firstOrNull()?.id ?: "earlier:$openingId"}",
            summary = summary,
            failedCount = sorted.count { it.state == GoatBotActivityStepState.FAILED },
            live = live || sorted.any { it.state == GoatBotActivityStepState.RUNNING },
            steps = sorted,
            earlier = earlier,
        )
    }

    for (entry in ordered) {
        when (entry) {
            is GoatBotEntry.WorkLog -> {
                if (!entry.isDiff) {
                    val state = when {
                        entry.isRunning -> GoatBotActivityStepState.RUNNING
                        entry.isFailed -> GoatBotActivityStepState.FAILED
                        else -> GoatBotActivityStepState.DONE
                    }
                    val label = entry.title.trim().ifEmpty { entry.detail.trim().ifEmpty { "Step" } }
                    pendingSteps.add(
                        GoatBotActivityStep(
                            id = entry.id,
                            runId = null,
                            atMillis = entry.createdAtMillis,
                            label = label,
                            state = state,
                        ),
                    )
                }
            }
            is GoatBotEntry.Bot, is GoatBotEntry.WorkResult -> {
                val hasEarlier = entry.id in earlierBeforeEntryIds
                if (pendingSteps.isNotEmpty() || hasEarlier) {
                    pendingSteps.forEach { foldedIds.add(it.id) }
                    beforeRow[entry.id] = GoatBotActivityMark.Steps(
                        buildLine(pendingSteps.toList(), entry.id, live = false, earlier = hasEarlier),
                    )
                    pendingSteps.clear()
                } else if (entry.id in elsewhereByEntryId) {
                    beforeRow[entry.id] = GoatBotActivityMark.Elsewhere(elsewhereByEntryId[entry.id])
                }
            }
            is GoatBotEntry.User -> {
                // User turns open a fresh stretch; unanchored logs before a user turn were never
                // added to foldedIds so they remain visible in settledRows instead of vanishing.
                pendingSteps.clear()
            }
            else -> Unit
        }
    }

    val trailing: GoatBotActivityMark? = when {
        pendingSteps.isNotEmpty() && (activeRunRunning || pendingSteps.any { it.state == GoatBotActivityStepState.RUNNING }) -> {
            pendingSteps.forEach { foldedIds.add(it.id) }
            GoatBotActivityMark.Steps(
                buildLine(pendingSteps.toList(), openingId = "end", live = activeRunRunning, earlier = false),
            )
        }
        trailingElsewhereHost != null -> GoatBotActivityMark.Elsewhere(trailingElsewhereHost)
        else -> null
    }
    return GoatBotActivityPlacement(
        beforeRow = beforeRow,
        trailing = trailing,
        foldedWorkLogIds = foldedIds,
    )
}

/**
 * Quiet collapsible steps summary rendered above a bot reply or trailing at the bottom of the chat
 * (`GoatBotStepsMark.tsx`). Collapsed by default; tapping expands an indented neutral-bordered step list.
 */
@Composable
internal fun GoatBotStepsAbove(
    mark: GoatBotActivityMark,
    conversationKey: String,
    openState: GoatBotStepsOpenState,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    when (mark) {
        is GoatBotActivityMark.Elsewhere -> {
            val host = mark.host?.trim()?.takeIf { it.isNotEmpty() }
            val label = if (host != null) "Steps ran on $host" else "Steps ran on another computer"
            Text(
                text = label,
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = modifier
                    .fillMaxWidth()
                    .padding(vertical = 4.dp)
                    .testTag("goat-bot-steps-elsewhere"),
            )
        }
        is GoatBotActivityMark.Steps -> {
            val line = mark.line
            val expanded = openState.isOpen(conversationKey, line.key)
            val headline = buildString {
                append(line.summary.ifBlank { "Work steps" })
                if (line.failedCount > 0) append(" · ${line.failedCount} failed")
                if (line.live) append(" · running")
            }
            val guideColor = colors.border
            Column(modifier = modifier.fillMaxWidth().padding(bottom = 4.dp)) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .clickable(role = Role.Button) {
                            openState.toggle(conversationKey, line.key)
                        }
                        .testTag("goat-bot-steps-toggle-${line.key}")
                        .describedAs(state = stringResource(if (expanded) R.string.rich_details_expanded else R.string.rich_details_collapsed))
                        .semantics(mergeDescendants = true) {
                            contentDescription = headline
                        }
                        .padding(vertical = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Icon(
                        imageVector = if (expanded) Icons.Rounded.KeyboardArrowDown else Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(16.dp),
                    )
                    Text(
                        text = headline,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                }
                if (expanded) {
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(start = 8.dp)
                            .drawBehind {
                                drawLine(
                                    color = guideColor,
                                    start = Offset(0f, 0f),
                                    end = Offset(0f, size.height),
                                    strokeWidth = GoatTokens.BorderWidth.toPx().coerceAtLeast(1f),
                                )
                            }
                            .padding(start = 12.dp, top = 2.dp, bottom = 4.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        val isKo = java.util.Locale.getDefault().language.equals("ko", ignoreCase = true)
                        if (line.earlier) {
                            Text(
                                text = if (isKo) "이전 작업은 표시되지 않음" else "Earlier work, not listed",
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                            )
                        }
                        line.steps.forEach { step ->
                            val stepText = when (step.state) {
                                GoatBotActivityStepState.RUNNING -> "${step.label} · ${if (isKo) "실행 중" else "running"}"
                                GoatBotActivityStepState.FAILED -> "${step.label} · ${if (isKo) "실패" else "failed"}"
                                GoatBotActivityStepState.DONE -> step.label
                            }
                            Text(
                                text = stepText,
                                style = MaterialTheme.typography.bodySmall,
                                color = if (step.state == GoatBotActivityStepState.FAILED) colors.danger else colors.foregroundMuted,
                                maxLines = 2,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }
            }
        }
    }
}
