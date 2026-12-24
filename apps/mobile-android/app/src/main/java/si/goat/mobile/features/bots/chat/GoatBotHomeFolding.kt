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
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.l10n.threadCopy
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.bots.RoutedMarkdown
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.foundation.layout.Box

/** RN `GoatBotTaskRow.tsx:21-23` long-summary fold thresholds. */
const val GOAT_BOT_TASK_SUMMARY_LINES: Int = 4
const val GOAT_BOT_TASK_SUMMARY_CHARS: Int = 160

/** Pure predicate matching RN `GoatBotTaskRow.tsx:161-162`. */
fun isLongTaskSummary(summary: String): Boolean =
    summary.length > GOAT_BOT_TASK_SUMMARY_CHARS || summary.split('\n').size > GOAT_BOT_TASK_SUMMARY_LINES

/**
 * Collapsible task summary matching RN `GoatBotTaskSummary` (`GoatBotTaskRow.tsx:148-196`):
 * clamps long summaries (`> 160` chars or `> 4` lines) to 4 lines with `"Show more"` / `"Show less"`,
 * keying expansion state to [workKey] so recycled rows never leak expanded state.
 */
@Composable
internal fun GoatBotTaskSummaryFold(
    workKey: String,
    summary: String,
    modifier: Modifier = Modifier,
) {
    if (summary.isBlank()) return
    val colors = GoatTheme.colors
    var expandedWorkKey by remember { mutableStateOf<String?>(null) }
    val expanded = expandedWorkKey == workKey
    val foldState = foldState(expanded)
    val isLong = remember(summary) { isLongTaskSummary(summary) }
    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        val foldedHeight = with(LocalDensity.current) { (MaterialTheme.typography.bodyMedium.lineHeight * GOAT_BOT_TASK_SUMMARY_LINES).toDp() }
        Box(if (isLong && !expanded) Modifier.heightIn(max = foldedHeight).clipToBounds() else Modifier) {
            RoutedMarkdown(summary, environmentId = null)
        }
        if (isLong) {
            Row(
                modifier = Modifier
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .clickable(role = Role.Button) {
                        expandedWorkKey = if (expanded) null else workKey
                    }
                    .semantics(mergeDescendants = true) {
                        stateDescription = foldState
                    },
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = stringResource(if (expanded) R.string.b22_bot_summary_less else R.string.b22_bot_summary_more),
                    style = MaterialTheme.typography.labelMedium,
                    fontWeight = FontWeight.Medium,
                    color = colors.foregroundMuted,
                )
            }
        }
    }
}

/**
 * Inline child-work details revealed under a task row when the user toggles `"Show work"`
 * (`MobileBotTaskList.tsx:163-265`, `mobileBotWorkDetails.tsx:120-185`).
 */
@Composable
internal fun GoatBotTaskChildWorkDetails(
    task: GoatBotWorkTask,
    openable: Boolean,
    canOpenThread: (environmentId: String, threadId: String) -> Boolean,
    onOpenThread: ((environmentId: String, threadId: String) -> Unit)?,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val hasThreads = task.threads.isNotEmpty()
    val hasActivity = task.activityPreview.isNotEmpty()
    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(start = 24.dp, top = 4.dp, bottom = 6.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (!hasThreads && !hasActivity) {
            Text(
                text = stringResource(R.string.b22_bot_no_other_work),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
        } else {
            task.threads.forEach { ref ->
                val threadOpenable = openable && onOpenThread != null && canOpenThread(ref.environmentId, ref.threadId)
                val title = ref.title?.takeIf { it.isNotBlank() } ?: ref.threadId
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .alpha(if (threadOpenable) 1f else 0.6f)
                        .clickable(enabled = threadOpenable, role = Role.Button) {
                            onOpenThread?.invoke(ref.environmentId, ref.threadId)
                        }
                        .semantics(mergeDescendants = true) { contentDescription = title },
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(
                        text = title,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                    if (threadOpenable) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                            contentDescription = null,
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(16.dp),
                        )
                    }
                }
            }
            val copy = threadCopy()
            val activityLines = task.activityPreview.mapNotNull { item ->
                when (item) {
                    is GoatBotPeekActivityItem.WorkFold -> copy(item.headingLabel())
                    is GoatBotPeekActivityItem.Message -> item.text.takeIf { it.isNotBlank() }
                }
            }
            if (activityLines.isNotEmpty()) {
                GoatBotTaskActivityDisclosure(entries = activityLines)
            }
        }
    }
}

/**
 * Collapsible `"Snoozed"` task section matching RN `MobileBotTaskList.tsx:266-298`.
 */
@Composable
internal fun GoatBotSnoozedTasksSection(
    snoozed: List<GoatBotWorkTask>,
    expanded: Boolean,
    openable: Boolean,
    onToggle: () -> Unit,
    onOpenTask: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    if (snoozed.isEmpty()) return
    val colors = GoatTheme.colors
    val foldState = foldState(expanded)
    val heading = stringResource(R.string.b22_bot_snoozed, snoozed.size)
    Column(modifier = modifier.fillMaxWidth()) {
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .clickable(role = Role.Button, onClick = onToggle)
                .semantics(mergeDescendants = true) {
                    contentDescription = heading
                    stateDescription = foldState
                }
                .padding(vertical = 6.dp),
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
                text = heading,
                style = MaterialTheme.typography.bodyMedium,
                fontWeight = FontWeight.SemiBold,
                color = colors.foreground,
                modifier = Modifier.weight(1f),
            )
        }
        if (expanded) {
            snoozed.forEach { task ->
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .alpha(if (openable) 1f else 0.6f)
                        .clickable(enabled = openable, role = Role.Button) { onOpenTask(task.taskId) }
                        .padding(start = 22.dp, top = 4.dp, bottom = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = task.title,
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}

/**
 * Collapsible `"Activity"` disclosure matching RN `MobileBotTaskActivity`
 * (`mobileBotWorkDetails.tsx:212-265`). Collapsed by default.
 */
@Composable
internal fun GoatBotTaskActivityDisclosure(
    entries: List<String>,
    incompleteBeforeLabel: String? = null,
    modifier: Modifier = Modifier,
) {
    if (entries.isEmpty() && incompleteBeforeLabel.isNullOrBlank()) return
    val colors = GoatTheme.colors
    var expanded by remember { mutableStateOf(false) }
    val foldState = foldState(expanded)
    val heading = stringResource(R.string.b22_bot_activity)
    Column(modifier = modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .clickable(role = Role.Button) { expanded = !expanded }
                .semantics(mergeDescendants = true) {
                    contentDescription = heading
                    stateDescription = foldState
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
                text = heading,
                style = MaterialTheme.typography.bodyMedium,
                fontWeight = FontWeight.Medium,
                color = colors.foreground,
            )
        }
        if (expanded) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(start = 22.dp, bottom = 6.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                entries.forEach { line ->
                    Text(
                        text = line,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foreground,
                    )
                }
                if (!incompleteBeforeLabel.isNullOrBlank()) {
                    Text(
                        text = stringResource(R.string.b22_bot_activity_incomplete, incompleteBeforeLabel),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
            }
        }
    }
}

@Composable
private fun foldState(expanded: Boolean): String = stringResource(if (expanded) R.string.b22_bot_expanded else R.string.b22_bot_collapsed)
