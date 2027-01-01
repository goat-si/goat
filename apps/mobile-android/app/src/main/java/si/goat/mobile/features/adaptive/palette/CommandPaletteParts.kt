package si.goat.mobile.features.adaptive.palette

import androidx.annotation.DrawableRes
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.Notes
import androidx.compose.material.icons.automirrored.outlined.MenuBook
import androidx.compose.material.icons.outlined.Archive
import androidx.compose.material.icons.outlined.ChatBubbleOutline
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.CreateNewFolder
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.Link
import androidx.compose.material.icons.outlined.MoreHoriz
import androidx.compose.material.icons.outlined.Palette
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.find.unavailableSearchHosts
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.ThreadMessageSearchMatch
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.richcontent.marks.InlineMarkScanner

/** The palette's labels from string resources. */
@Composable
internal fun paletteLabels(): PaletteLabels {
    val inProject = stringResource(R.string.palette_new_thread_in_project, "%PROJECT%")
    return PaletteLabels(
        openNotes = stringResource(R.string.palette_open_notes),
        newThreadIn = stringResource(R.string.palette_new_thread_in),
        newThreadInProject = { project -> inProject.replace("%PROJECT%", project) },
        addProject = stringResource(R.string.palette_add_project),
        openSettings = stringResource(R.string.palette_open_settings),
        appearance = stringResource(R.string.palette_appearance),
        manageEnvironments = stringResource(R.string.palette_manage_environments),
        scheduledTasks = stringResource(R.string.palette_scheduled_tasks),
        usage = stringResource(R.string.palette_usage),
        archivedThreads = stringResource(R.string.palette_archived_threads),
        openMemory = stringResource(R.string.palette_open_memory),
        copyThreadId = stringResource(R.string.palette_copy_thread_id),
        goToFile = stringResource(R.string.palette_go_to_file),
        openTerminal = stringResource(R.string.palette_open_terminal),
        reviewChanges = stringResource(R.string.palette_review_changes),
        copyReference = stringResource(R.string.palette_copy_reference),
        newThread = stringResource(R.string.action_new_thread),
        untitledThread = stringResource(R.string.palette_untitled_thread),
    )
}

/** Message search results for one query (RN useThreadSearch: query, matches, isPending, failed). */
internal data class PaletteMessageSearch(
    val query: String,
    val matches: List<ThreadMessageSearchMatch>,
    val pending: Boolean,
    val failed: Boolean,
)

/**
 * Runs the host message search for [query] on the connected machines (CommandPalette.tsx:310-334). A query
 * starting with ">" searches actions only and asks nothing. Earlier matches stay while a new query loads.
 */
@Composable
internal fun rememberPaletteMessageSearch(
    coreClient: GoatCoreClient,
    environmentIds: List<String>,
    query: String,
): PaletteMessageSearch {
    val effective = if (query.startsWith(">")) "" else query
    var state by remember { mutableStateOf(PaletteMessageSearch("", emptyList(), pending = false, failed = false)) }
    LaunchedEffect(coreClient, environmentIds, effective) {
        if (effective.isBlank() || environmentIds.isEmpty()) {
            state = PaletteMessageSearch(effective, emptyList(), pending = false, failed = false)
            return@LaunchedEffect
        }
        state = state.copy(pending = true, failed = false)
        state = when (val result = coreClient.searchThreadMessages(environmentIds, effective)) {
            is CoreValueResult.Success -> {
                val matches = result.value.filter { it.source == "user" || it.source == "assistant" }
                // "No results" would be wrong while a machine did not answer.
                PaletteMessageSearch(effective, matches, pending = false, failed = matches.isEmpty() && result.value.unavailableSearchHosts.isNotEmpty())
            }
            is CoreValueResult.Failure -> PaletteMessageSearch(effective, emptyList(), pending = false, failed = true)
        }
    }
    return state
}

private class RankedMessage(val match: ThreadMessageSearchMatch) : RankableMessageMatch {
    override val quality: Double? get() = match.quality
    override val hits: Int? get() = match.hits
    override val messageCreatedAt: String? get() = match.messageCreatedAt
}

/** RN rankedMessageKeys (CommandPalette.tsx:598-611): message matches ranked, without threads whose title already matches. */
internal fun rankPaletteMessageKeys(
    items: List<CommandPaletteItem>,
    matches: List<ThreadMessageSearchMatch>,
    query: String,
    nowMs: Long,
): List<String> {
    val subjects = items.mapNotNull { item -> item.threadSearch?.let { item.key to it } }.toMap()
    fun keyOf(match: ThreadMessageSearchMatch) = threadSearchMatchKey(match.environmentId, match.threadId)
    return rankMessageMatches(
        matches = matches.map(::RankedMessage),
        subjectOf = { subjects[keyOf(it.match)] },
        normalizedQuery = foldSearchQuery(query),
        nowMs = nowMs,
        options = RankMessageMatchesOptions(withoutTitleMatches = true),
    ).map { keyOf(it.match) }
}

/** One palette row of at least 50dp (CommandPalette.tsx:112-205): icon, highlighted title, then detail, match hint or message. */
@Composable
internal fun PaletteRow(result: CommandPaletteResult, selected: Boolean, snippet: String?, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    val item = result.item
    val muted = colors.foregroundMuted
    Row(
        Modifier
            .fillMaxWidth()
            .padding(horizontal = 8.dp)
            .heightIn(min = 50.dp)
            .background(if (selected) colors.navSelectedIndicator else Color.Transparent, RoundedCornerShape(12.dp))
            .clickable(role = Role.Button, onClick = onClick)
            .semantics { this.selected = selected }
            .padding(horizontal = 12.dp, vertical = 3.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(Modifier.width(28.dp), contentAlignment = Alignment.Center) { PaletteIcon(item) }
        Column(Modifier.weight(1f)) {
            Text(
                text = highlighted(item.title, result.titleRanges),
                style = MaterialTheme.typography.bodyLarge,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            val hint = result.matchHint
            val second = when {
                snippet != null -> AnnotatedString(InlineMarkScanner.strip(snippet, excerpt = true))
                hint != null -> buildAnnotatedString {
                    append(hintLabel(hint.label) + ": ")
                    append(highlighted(hint.text, hint.ranges))
                }
                item.detail != null -> AnnotatedString(item.detail)
                else -> null
            }
            if (second != null) {
                Text(second, style = MaterialTheme.typography.bodyMedium, color = muted, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}

@Composable
private fun hintLabel(label: String): String = when (label) {
    "Project" -> stringResource(R.string.palette_hint_project)
    "Environment" -> stringResource(R.string.palette_hint_environment)
    "Branch" -> stringResource(R.string.palette_hint_branch)
    else -> label
}

private fun highlighted(text: String, ranges: List<SearchRange>): AnnotatedString = buildAnnotatedString {
    if (ranges.isEmpty()) {
        append(text)
        return@buildAnnotatedString
    }
    splitSearchText(text, ranges).forEach { part ->
        if (part.highlighted) withStyle(SpanStyle(fontWeight = FontWeight.Bold)) { append(part.text) } else append(part.text)
    }
}

/** RN ACTION_ICONS (CommandPalette.tsx:104-118) with the app's own glyphs where it has them. */
@Composable
private fun PaletteIcon(item: CommandPaletteItem) {
    val tint = GoatTheme.colors.foregroundMuted
    @DrawableRes val drawable: Int? = when (item.key) {
        "newTask", "newThread" -> R.drawable.ic_goat_new_thread
        "settings" -> R.drawable.ic_goat_settings
        "usage" -> R.drawable.ic_goat_usage
        "review" -> R.drawable.ic_goat_pull_requests
        else -> null
    }
    if (drawable != null) {
        Icon(painterResource(drawable), contentDescription = null, modifier = Modifier.size(20.dp), tint = tint)
        return
    }
    val vector: ImageVector = when {
        item.kind == CommandPaletteItemKind.THREAD -> Icons.Outlined.ChatBubbleOutline
        item.kind == CommandPaletteItemKind.PROJECT -> Icons.Outlined.Folder
        item.key == "notes" -> Icons.AutoMirrored.Outlined.Notes
        item.key == "addProject" -> Icons.Outlined.CreateNewFolder
        item.key == "appearance" -> Icons.Outlined.Palette
        item.key == "environments" -> Icons.Outlined.Computer
        item.key == "archive" -> Icons.Outlined.Archive
        item.key == "files" -> Icons.Outlined.Description
        item.key == "terminal" -> Icons.Outlined.Terminal
        item.key == "copy-thread-id" -> Icons.Outlined.ContentCopy
        // RN ACTION_ICONS: memory "book", copyThreadReference "link".
        item.key == "memory" -> Icons.AutoMirrored.Outlined.MenuBook
        item.key == "copyThreadReference" -> Icons.Outlined.Link
        else -> Icons.Outlined.MoreHoriz
    }
    Icon(vector, contentDescription = null, modifier = Modifier.size(20.dp), tint = tint)
}
