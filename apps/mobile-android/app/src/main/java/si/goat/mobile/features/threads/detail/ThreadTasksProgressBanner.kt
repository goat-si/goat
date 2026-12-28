package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.FormatListNumbered
import androidx.compose.material.icons.rounded.RadioButtonChecked
import androidx.compose.material.icons.rounded.RadioButtonUnchecked
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.json.JSONObject
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.threads.ThreadRunBoundary

internal enum class ThreadTaskStatus { PENDING, RUNNING, COMPLETED }

internal data class ThreadTaskStep(val id: String, val text: String, val status: ThreadTaskStatus)

/** The steps of one todo_list turn item. */
internal data class ThreadTaskList(val itemId: String, val runId: String?, val steps: List<ThreadTaskStep>) {
    companion object {
        fun parse(itemId: String, runId: String?, item: JSONObject): ThreadTaskList? {
            val raw = item.optJSONArray("steps") ?: return null
            val steps = (0 until raw.length()).mapNotNull { index ->
                val step = raw.optJSONObject(index) ?: return@mapNotNull null
                val text = step.optString("text").trim().ifEmpty { return@mapNotNull null }
                val status = when (step.optString("status").trim().lowercase(java.util.Locale.ROOT)) {
                    "completed", "done" -> ThreadTaskStatus.COMPLETED
                    "running", "in_progress", "inprogress" -> ThreadTaskStatus.RUNNING
                    else -> ThreadTaskStatus.PENDING
                }
                ThreadTaskStep(step.optString("id").ifBlank { "$text:$index" }, text, status)
            }
            return if (steps.isEmpty()) null else ThreadTaskList(itemId, runId, steps)
        }
    }
}

internal data class ThreadTasksPresentation(
    val steps: List<ThreadTaskStep>,
    val completed: Int,
    val currentStep: String,
)

/**
 * RN deriveComposerTasksFromProjection: the list hides once its turn ends with every step done, and an unfinished list
 * hides when a later run starts. Claude keeps its list across runs ([keepAcrossRuns]).
 */
internal fun presentThreadTasks(
    list: ThreadTaskList?,
    isStreaming: Boolean,
    runs: List<ThreadRunBoundary>,
    keepAcrossRuns: Boolean,
): ThreadTasksPresentation? {
    if (list == null) return null
    val latestRunId = runs.lastOrNull { it.startedAtEpochMs != null }?.runId
    val ofLatestRun = list.runId == null || latestRunId == null || list.runId == latestRunId
    val completed = list.steps.count { it.status == ThreadTaskStatus.COMPLETED }
    if (completed == list.steps.size && !(isStreaming && ofLatestRun)) return null
    if (!ofLatestRun && !keepAcrossRuns) return null
    val current = list.steps.firstOrNull { it.status == ThreadTaskStatus.RUNNING }
        ?: list.steps.firstOrNull { it.status == ThreadTaskStatus.PENDING }
        ?: list.steps.last()
    return ThreadTasksPresentation(list.steps, completed, current.text)
}

internal object ThreadTasksCopy {
    fun count(done: Int, total: Int, ko: Boolean = ComposerCopy.isKorean()): String =
        if (ko) "작업 $done/$total" else "$done/$total ${if (total == 1) "task" else "tasks"}"

    fun expanded(open: Boolean, ko: Boolean = ComposerCopy.isKorean()): String = when {
        ko -> if (open) "펼쳐짐" else "접힘"
        else -> if (open) "Expanded" else "Collapsed"
    }

    fun status(status: ThreadTaskStatus, ko: Boolean = ComposerCopy.isKorean()): String = when (status) {
        ThreadTaskStatus.COMPLETED -> if (ko) "완료" else "Completed"
        ThreadTaskStatus.RUNNING -> if (ko) "실행 중" else "Running"
        ThreadTaskStatus.PENDING -> if (ko) "대기 중" else "Pending"
    }
}

/** Tasks progress above the composer: done/total and the active step, with every step when expanded. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun ThreadTasksProgressBanner(tasks: ThreadTasksPresentation, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    var expanded by rememberSaveable { mutableStateOf(false) }
    val reveal = remember { BringIntoViewRequester() }
    // This is the last row of a scrolling column, so its steps open below the visible part.
    LaunchedEffect(expanded) {
        if (expanded) {
            withFrameNanos {}
            reveal.bringIntoView()
        }
    }
    ThreadBannerCard(modifier.bringIntoViewRequester(reveal)) {
        val openState = ThreadTasksCopy.expanded(expanded)
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatLayout.MinTouchTarget)
                .clickable(role = Role.Button) { expanded = !expanded }
                .semantics { stateDescription = openState }
                .padding(horizontal = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            ThreadBannerIcon(Icons.Rounded.FormatListNumbered)
            Text(
                text = ThreadTasksCopy.count(tasks.completed, tasks.steps.size),
                style = PendingNoteStyle.copy(fontWeight = FontWeight.SemiBold, fontFeatureSettings = "tnum"),
                color = colors.foreground,
                maxLines = 1,
            )
            Text(
                text = tasks.currentStep,
                style = PendingNoteStyle,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            ThreadDisclosureChevron(expanded = expanded, pointsRight = false, size = 13.dp, color = colors.foregroundMuted)
        }
        if (expanded) {
            HorizontalDivider(color = colors.border, thickness = GoatLayout.BorderWidth)
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(max = 196.dp)
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 12.dp, vertical = 8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                tasks.steps.forEach { ThreadTaskStepRow(it) }
            }
        }
    }
}

@Composable
private fun ThreadTaskStepRow(step: ThreadTaskStep) {
    val colors = GoatTheme.colors
    val statusLabel = ThreadTasksCopy.status(step.status)
    Row(
        modifier = Modifier.fillMaxWidth().semantics(mergeDescendants = true) { stateDescription = statusLabel },
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(
            imageVector = when (step.status) {
                ThreadTaskStatus.COMPLETED -> Icons.Rounded.CheckCircle
                ThreadTaskStatus.RUNNING -> Icons.Rounded.RadioButtonChecked
                ThreadTaskStatus.PENDING -> Icons.Rounded.RadioButtonUnchecked
            },
            contentDescription = null,
            tint = if (step.status == ThreadTaskStatus.RUNNING) colors.foreground else colors.foregroundTertiary,
            modifier = Modifier.padding(top = 1.dp).size(14.dp),
        )
        Text(
            text = step.text,
            style = if (step.status == ThreadTaskStatus.RUNNING) PendingNoteStyle.copy(fontWeight = FontWeight.Medium) else PendingNoteStyle,
            color = if (step.status == ThreadTaskStatus.RUNNING) colors.foreground else colors.foregroundMuted,
            textDecoration = if (step.status == ThreadTaskStatus.COMPLETED) TextDecoration.LineThrough else null,
            modifier = Modifier.weight(1f),
        )
    }
}
