package si.goat.mobile.features.threads.launched

import android.content.res.Resources
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.DoneAll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.text
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.text.NumberFormat
import kotlin.math.roundToInt
import si.goat.mobile.R
import si.goat.mobile.core.ffi.RustExternalJob
import si.goat.mobile.core.ffi.RustGroupSummaryPart
import si.goat.mobile.designsystem.l10n.firstLocale
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.LocalGoatColors
import si.goat.mobile.designsystem.theme.sheet
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2Row
import si.goat.mobile.features.threads.list.ThreadsFoldChevron
import si.goat.mobile.features.threads.list.ThreadsScreenRow
import si.goat.mobile.features.threads.list.ThreadsScreenRowScope

/** "1,475 threads · 13 running · 42 unread" in the language and number format of the phone. */
internal fun groupSummaryText(resources: Resources, parts: List<RustGroupSummaryPart>): String {
    val numbers = NumberFormat.getIntegerInstance(resources.configuration.firstLocale)
    return parts.joinToString(" · ") {
        when (it) {
            is RustGroupSummaryPart.Threads -> counted(resources, R.plurals.launched_threads, it.count)
            is RustGroupSummaryPart.NeedsYou -> counted(resources, R.plurals.launched_needs_you, it.count)
            is RustGroupSummaryPart.Running -> resources.getString(R.string.launched_running, numbers.format(it.count))
            is RustGroupSummaryPart.Unread -> resources.getString(R.string.launched_unread, numbers.format(it.count))
            RustGroupSummaryPart.Job -> resources.getString(R.string.launched_job)
        }
    }
}

private fun counted(resources: Resources, words: Int, count: Long): String = resources.getQuantityString(
    words, count.coerceAtMost(Int.MAX_VALUE.toLong()).toInt(), NumberFormat.getIntegerInstance(resources.configuration.firstLocale).format(count),
)

/** The same line for the eye: it breaks between two counts and never inside one, also where a language breaks between any two letters. */
internal fun withWholeCounts(summary: String): String = summary.split(" · ").joinToString(" · ") { count ->
    buildString {
        count.forEachIndexed { index, letter ->
            if (index > 0 && letter >= FIRST_EAST_ASIAN_LETTER) append(WORD_JOINER)
            append(if (letter == ' ') NO_BREAK_SPACE else letter)
        }
    }
}

private const val FIRST_EAST_ASIAN_LETTER = '\u2E80'
private const val WORD_JOINER = '\u2060'
private const val NO_BREAK_SPACE = '\u00A0'

/** The line of a group or a job. Screen readers get the plain text. */
@Composable
internal fun GroupSummaryText(parts: List<RustGroupSummaryPart>, modifier: Modifier = Modifier) {
    val resources = LocalContext.current.resources
    val configuration = LocalConfiguration.current
    val summary = remember(parts, configuration) { groupSummaryText(resources, parts) }
    Text(
        withWholeCounts(summary), modifier.clearAndSetSemantics { text = AnnotatedString(summary) }, style = MaterialTheme.typography.bodySmall,
        color = GoatTheme.colors.foregroundMuted, maxLines = 2, overflow = TextOverflow.Ellipsis,
    )
}

/** The chevron and the line behind it, on the rows that open a sheet. The chevron stands at the middle of the first line, at every text size. */
@Composable
internal fun LineThatOpens(modifier: Modifier = Modifier, line: @Composable () -> Unit) {
    val middle = with(LocalDensity.current) { MaterialTheme.typography.bodySmall.fontSize.toPx() } * HALF_DIGIT_HEIGHT
    Row(modifier, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        ThreadsFoldChevron(expanded = false, Modifier.alignBy { it.measuredHeight / 2 + middle.roundToInt() })
        Box(Modifier.alignByBaseline()) { line() }
    }
}

/** Of the text size, above the baseline. */
private const val HALF_DIGIT_HEIGHT = 0.36f

/** The line under a coordinator. It opens the sheet of its threads. */
@Composable
internal fun LaunchedGroupLine(parts: List<RustGroupSummaryPart>, onOpen: () -> Unit, modifier: Modifier = Modifier) {
    // The line belongs to the thread above it. The rest of the touch target is the gap to the next one.
    LineThatOpens(
        modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clickable(role = Role.Button, onClickLabel = stringResource(R.string.launched_open_threads), onClick = onOpen)
            .padding(horizontal = 20.dp, vertical = 2.dp),
    ) { GroupSummaryText(parts) }
}

/** The last line of the list. It opens the jobs that ended. */
@Composable
internal fun PastJobsLine(count: Long, onOpen: () -> Unit, modifier: Modifier = Modifier) {
    val resources = LocalContext.current.resources
    val configuration = LocalConfiguration.current
    val text = remember(count, configuration) { counted(resources, R.plurals.launched_past_jobs, count) }
    LineThatOpens(
        modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clickable(role = Role.Button, onClickLabel = stringResource(R.string.launched_open_past_jobs), onClick = onOpen)
            .padding(horizontal = 20.dp, vertical = 14.dp),
    ) { Text(text, style = MaterialTheme.typography.bodySmall, color = GoatTheme.colors.foregroundMuted) }
}

/** A job: its title, the client that started it, and its line. A long title is cut before the client is. */
@Composable
internal fun JobListRow(job: RustExternalJob, parts: List<RustGroupSummaryPart>, onOpen: () -> Unit, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    Column(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clickable(role = Role.Button, onClickLabel = stringResource(R.string.launched_open_job), onClick = onOpen)
            .semantics(mergeDescendants = true) { }
            .padding(horizontal = 20.dp, vertical = 10.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(
                job.title, Modifier.weight(1f, fill = false), color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis,
                style = MaterialTheme.typography.bodyLarge.copy(fontWeight = if (job.counts.unread > 0L) FontWeight.SemiBold else FontWeight.Medium),
            )
            Text(
                job.clientLabel, Modifier.widthIn(max = MAX_CLIENT_WIDTH), color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis,
                style = MaterialTheme.typography.bodySmall,
            )
        }
        LineThatOpens { GroupSummaryText(parts) }
    }
}

/** A client name is cut only when it would leave no room for the title. */
private val MAX_CLIENT_WIDTH = 180.dp

/** Both sheets take this share of the screen, whatever they hold. */
internal const val LAUNCHED_SHEET_HEIGHT = 0.92f
private const val ROWS_BEFORE_THE_END = 5

/** The rows of the thread list paint the colour of the screen behind them. On a sheet that is the colour of the sheet. */
@Composable
internal fun OnSheet(content: @Composable () -> Unit) {
    val colors = GoatTheme.colors
    val onSheet = remember(colors) { colors.copy(screen = colors.sheet) }
    CompositionLocalProvider(LocalGoatColors provides onSheet, content = content)
}

/** A thread as the list shows it. Only a thread the list holds has its swipe and menu actions here. */
@Composable
internal fun SheetThreadRow(entry: ThreadListV2Entry.ThreadRow, scope: ThreadsScreenRowScope) {
    if (entry.thread.id in scope.state.metadataByThreadId) {
        ThreadsScreenRow(entry, scope, liveTickNowMs = null)
    } else {
        ThreadListV2Row(
            entry = entry, onOpenThread = { scope.onOpenThreadByRef(entry.thread.environmentId, entry.thread.id) },
            onOpenPullRequest = scope.onOpenPullRequest, onDismissWoke = null,
        )
    }
}

/** In the header of a sheet with unread threads. */
@Composable
internal fun MarkAllReadButton(onClick: () -> Unit) = IconButton(onClick) {
    Icon(Icons.Outlined.DoneAll, stringResource(R.string.threads_priority_mark_all_read), tint = GoatTheme.colors.foreground)
}

/** Loading, a failure with Retry, or nothing. */
@Composable
internal fun SheetFooter(
    isLoading: Boolean, hasFailed: Boolean, onRetry: () -> Unit, loading: Int = R.string.launched_loading, failed: Int = R.string.launched_load_failed,
) {
    if (!isLoading && !hasFailed) return
    val loadingText = stringResource(loading)
    Row(
        Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget).padding(horizontal = 20.dp).semantics { liveRegion = LiveRegionMode.Polite },
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (isLoading) {
            Box(Modifier.fillMaxWidth().semantics { contentDescription = loadingText }, contentAlignment = Alignment.Center) {
                CircularProgressIndicator(Modifier.size(18.dp), color = GoatTheme.colors.foregroundMuted, strokeWidth = 2.dp)
            }
        } else {
            Text(stringResource(failed), Modifier.weight(1f), style = MaterialTheme.typography.bodySmall, color = GoatTheme.colors.foregroundMuted)
            TextButton(onRetry) { Text(stringResource(R.string.action_retry), color = GoatTheme.colors.foreground) }
        }
    }
}

/** Asks for the next page when the end of the list is near. A page that failed waits for Retry. */
@Composable
internal fun LoadNearTheEnd(list: LazyListState, canLoad: Boolean, rowCount: Int, onLoad: () -> Unit) {
    val isNear by remember(list) {
        derivedStateOf { list.layoutInfo.let { info -> info.totalItemsCount > 0 && (info.visibleItemsInfo.lastOrNull()?.index ?: 0) >= info.totalItemsCount - ROWS_BEFORE_THE_END } }
    }
    LaunchedEffect(isNear, canLoad, rowCount) { if (isNear && canLoad) onLoad() }
}
