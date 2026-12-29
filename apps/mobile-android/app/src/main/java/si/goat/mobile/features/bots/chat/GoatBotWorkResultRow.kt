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
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.KeyboardArrowDown
import androidx.compose.material.icons.outlined.Remove
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.collapse
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.expand
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.bots.LocalBotLinks
import si.goat.mobile.features.bots.RoutedMarkdown

/** Results that follow each other within this time share a row. A longer pause gets its own time stamp in the chat anyway. */
private const val JOIN_GAP_MS = GoatBotTimeline.STAMP_GAP_MS

/** Puts results in a row into one entry. One that asks the person something keeps a row of its own. */
internal fun joinGoatBotWorkResults(entries: List<GoatBotEntry>): List<GoatBotEntry> {
    if (entries.count { it is GoatBotEntry.WorkResult } < 2) return entries
    val out = ArrayList<GoatBotEntry>(entries.size)
    for (entry in entries) {
        val last = out.lastOrNull()
        val joins = entry is GoatBotEntry.WorkResult && last is GoatBotEntry.WorkResult &&
            (last.results + entry.results).none { it.needsAnswer } &&
            entry.results.first().atMillis - last.results.last().atMillis in 0 until JOIN_GAP_MS
        if (joins) out[out.lastIndex] = (last as GoatBotEntry.WorkResult).copy(results = last.results + (entry as GoatBotEntry.WorkResult).results) else out += entry
    }
    return out
}

/** The results of each piece of work, oldest first, in the order the work first shows. One worker can report more than once. */
internal fun goatBotWorks(results: List<GoatBotWorkResult>): List<List<GoatBotWorkResult>> =
    results.groupBy { result -> if (result.isSchedule) "schedule:${result.title}" else result.threadId?.let { "thread:${it}" } ?: "title:${result.title}" }.values.toList()

/** What a worker or a scheduled task reported, as one line that opens to the report. */
@Composable
internal fun GoatBotWorkResultRow(entry: GoatBotEntry.WorkResult, isFound: Boolean = false) {
    val works = goatBotWorks(entry.results)
    val single = works.singleOrNull()
    if (single != null) return ResultRow(single, isFound)
    var open by rememberSaveable(entry.id) { mutableStateOf(false) }
    LaunchedEffect(isFound) { if (isFound) open = true }
    val newest = works.map { it.last() }
    val failed = newest.count { it.state == GoatBotWorkResultState.FAILED }
    val count = newest.size
    val title = stringResource(
        when {
            failed > 0 -> R.string.b26_work_count
            newest.all { it.state == GoatBotWorkResultState.DONE } -> R.string.b26_work_count_done
            else -> R.string.b26_work_count_ended
        },
        count,
    )
    Column(Modifier.fillMaxWidth()) {
        FoldLine(
            icon = if (failed > 0) Icons.Outlined.ErrorOutline else Icons.Outlined.Check,
            tint = if (failed > 0) GoatTheme.colors.danger else GoatTheme.colors.foregroundMuted,
            title = title, state = if (failed > 0) stringResource(R.string.b26_work_count_failed, failed) else null, isFailure = failed > 0,
            atMillis = entry.results.last().atMillis, open = open,
        ) { open = it }
        if (open) Column(Modifier.padding(start = 24.dp)) { works.forEach { ResultRow(it, isFound) } }
    }
}

@Composable
private fun ResultRow(work: List<GoatBotWorkResult>, isFound: Boolean) {
    val result = work.last()
    // Kept under the first result, so the next one of the same work leaves an open report open.
    var open by rememberSaveable(work.first().id) { mutableStateOf(result.needsAnswer) }
    LaunchedEffect(isFound) { if (isFound) open = true }
    val colors = GoatTheme.colors
    val isFailure = result.state == GoatBotWorkResultState.FAILED
    Column(Modifier.fillMaxWidth()) {
        FoldLine(
            icon = when (result.state) {
                GoatBotWorkResultState.DONE -> Icons.Outlined.Check
                GoatBotWorkResultState.FAILED -> Icons.Outlined.ErrorOutline
                GoatBotWorkResultState.STOPPED, GoatBotWorkResultState.ENDED -> Icons.Outlined.Remove
            },
            tint = if (isFailure) colors.danger else colors.foregroundMuted,
            title = result.title,
            state = stringResource(stateLabel(result.state)),
            isFailure = isFailure, atMillis = result.atMillis, open = open,
        ) { open = it }
        if (open) {
            Report(result)
            work.dropLast(1).asReversed().forEach { earlier ->
                val time = remember(earlier.atMillis) { formatBotMessageClock(earlier.atMillis) }
                val label = listOf(stringResource(R.string.b34_work_earlier), stringResource(stateLabel(earlier.state)), time).filter(String::isNotBlank)
                Text(
                    label.joinToString(" · "), Modifier.padding(start = 24.dp, top = 4.dp, bottom = 4.dp), style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
                Report(earlier, opensWork = false)
            }
        }
    }
}

private fun stateLabel(state: GoatBotWorkResultState): Int = when (state) {
    GoatBotWorkResultState.DONE -> R.string.b22_bot_state_done
    GoatBotWorkResultState.FAILED -> R.string.b22_bot_state_failed
    GoatBotWorkResultState.STOPPED -> R.string.b22_bot_state_stopped
    GoatBotWorkResultState.ENDED -> R.string.b26_work_ended
}

@Composable
private fun Report(result: GoatBotWorkResult, opensWork: Boolean = true) {
    val links = LocalBotLinks.current
    Column(Modifier.fillMaxWidth().padding(start = 24.dp, bottom = 8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (result.body.isBlank()) {
            Text(stringResource(R.string.b26_work_no_report), style = MaterialTheme.typography.bodySmall, color = GoatTheme.colors.foregroundMuted)
        } else {
            RoutedMarkdown(result.body, environmentId = null, modifier = Modifier.fillMaxWidth())
        }
        val address = result.threadId?.takeIf { opensWork }?.let { "goat-thread://v1/${it}" }
        if (address != null && links?.canOpen(address) == true) TextAction(stringResource(R.string.inbox_queue_open_thread)) { links.open(address) }
    }
}

/** One line: mark, title, state and time. The title gives way first. */
@Composable
private fun FoldLine(icon: ImageVector, tint: Color, title: String, state: String?, isFailure: Boolean, atMillis: Long, open: Boolean, onOpen: (Boolean) -> Unit) {
    val colors = GoatTheme.colors
    val time = remember(atMillis) { formatBotMessageClock(atMillis) }
    val label = listOfNotNull(title, state, time.ifBlank { null }).joinToString(" · ")
    Row(
        Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget).clickable(role = Role.Button) { onOpen(!open) }.semantics {
            if (open) collapse { onOpen(false); true } else expand { onOpen(true); true }
        },
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(Modifier.fillMaxWidth().clearAndSetSemantics { contentDescription = label }, verticalAlignment = Alignment.CenterVertically) {
            Icon(icon, null, Modifier.padding(end = 8.dp).size(16.dp), tint = tint)
            Text(
                title, Modifier.weight(1f, fill = false), style = MaterialTheme.typography.bodyMedium, color = colors.foreground, maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (state != null) Text(" · ${state}", style = MaterialTheme.typography.bodySmall, color = if (isFailure) colors.danger else colors.foregroundMuted, maxLines = 1)
            if (time.isNotBlank()) Text(" · ${time}", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, maxLines = 1)
            Icon(
                if (open) Icons.Outlined.KeyboardArrowDown else Icons.AutoMirrored.Outlined.KeyboardArrowRight, null, Modifier.padding(start = 4.dp).size(16.dp),
                tint = colors.foregroundMuted,
            )
        }
    }
}

@Composable
private fun TextAction(label: String, onClick: () -> Unit) = Row(
    Modifier.heightIn(min = GoatTokens.MinTouchTarget).clickable(role = Role.Button, onClick = onClick), verticalAlignment = Alignment.CenterVertically,
) { Text(label, style = MaterialTheme.typography.labelLarge, color = GoatTheme.colors.foreground) }

/** The sentence for a failure in the app's language. */
@Composable
internal fun GoatBotFailure.sentence(): String = stringResource(
    when (kind) {
        GoatBotFailureKind.RUN -> R.string.b26_failure_run
        GoatBotFailureKind.STEP -> R.string.b26_failure_step
        GoatBotFailureKind.USAGE_LIMIT -> R.string.b26_failure_usage
    },
)

/** What the computer reported, closed until the person asks for it. */
@Composable
internal fun GoatBotFailureDetails(entryId: String?, detail: String) {
    var open by rememberSaveable(entryId) { mutableStateOf(false) }
    val label = stringResource(R.string.b26_failure_details)
    Row(
        Modifier.heightIn(min = GoatTokens.MinTouchTarget).clickable(role = Role.Button) { open = !open }.semantics {
            if (open) collapse { open = false; true } else expand { open = true; true }
        },
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, style = MaterialTheme.typography.labelLarge, color = GoatTheme.colors.foreground)
        Icon(
            if (open) Icons.Outlined.KeyboardArrowDown else Icons.AutoMirrored.Outlined.KeyboardArrowRight, null, Modifier.padding(start = 4.dp).size(16.dp),
            tint = GoatTheme.colors.foregroundMuted,
        )
    }
    if (open) GoatSelectionContainer {
        Text(detail, Modifier.fillMaxWidth(), style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace), color = GoatTheme.colors.foregroundMuted)
    }
}

/** A line the computer wrote for the person, such as a webhook post: the text without a bubble, since no bot said it. */
@Composable
internal fun GoatBotNoticeRow(text: String, atMillis: Long) {
    Column(Modifier.fillMaxWidth().padding(vertical = 4.dp)) {
        RoutedMarkdown(text, environmentId = null, modifier = Modifier.fillMaxWidth())
        GoatBotTimeCaption(atMillis, Modifier.padding(top = 2.dp))
    }
}
