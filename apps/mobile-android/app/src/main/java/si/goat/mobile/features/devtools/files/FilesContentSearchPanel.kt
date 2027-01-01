package si.goat.mobile.features.devtools.files

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.util.UUID
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatSegmentedControl
import si.goat.mobile.designsystem.components.GoatStateCard
import si.goat.mobile.designsystem.l10n.filesCopy
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.git.WorkspaceSearchContentsResult
import si.goat.mobile.features.git.WorkspaceSearchMatch
import si.goat.mobile.features.git.WorkspaceSearchMatchRange
import si.goat.mobile.features.liveview.LiveViewHostRpc

/** What the Files search field looks through. */
enum class FilesSearchMode(val label: String) {
    NAMES("Names"),
    CONTENTS("Contents"),
}

data class FilesContentSearchState(
    val mode: FilesSearchMode = FilesSearchMode.NAMES,
    val query: String = "",
    val isSearching: Boolean = false,
    val result: WorkspaceSearchContentsResult = WorkspaceSearchContentsResult(emptyList()),
    val errorMessage: String? = null,
)

/** Searches inside the workspace's files while the search field is in [FilesSearchMode.CONTENTS]. */
internal class FilesContentSearch(
    private val scope: () -> CoroutineScope,
    private val debounceMs: Long,
    private val search: suspend (String) -> CoreValueResult<WorkspaceSearchContentsResult>,
) {
    private val _state = MutableStateFlow(FilesContentSearchState())
    val state: StateFlow<FilesContentSearchState> = _state.asStateFlow()
    private var job: Job? = null

    val isOn: Boolean get() = _state.value.mode == FilesSearchMode.CONTENTS

    fun setMode(mode: FilesSearchMode) = _state.update { it.copy(mode = mode) }

    /** Starts over for [text]; only the latest text is searched, once typing pauses. */
    fun run(text: String) {
        job?.cancel()
        val query = text.trim()
        val wanted = isOn && query.isNotEmpty()
        _state.update { FilesContentSearchState(mode = it.mode, query = query, isSearching = wanted) }
        if (!wanted) return
        job = scope().launch {
            if (debounceMs > 0L) delay(debounceMs)
            val answer = search(query)
            _state.update {
                // A cancelled search can still answer: its text is no longer the one shown.
                if (it.query != query || !it.isSearching) return@update it
                when (answer) {
                    is CoreValueResult.Success -> it.copy(isSearching = false, result = answer.value)
                    is CoreValueResult.Failure -> it.copy(isSearching = false, errorMessage = answer.message)
                }
            }
        }
    }
}

internal const val CONTENT_SEARCH_LIMIT = 200

/**
 * `workspace_search_contents` for a folder that is not the thread's own, such as a project's files. The thread form is
 * [si.goat.mobile.features.git.GitHostCalls.searchWorkspaceContents], which always searches the thread's folder.
 */
internal suspend fun searchFolderContents(
    rpc: LiveViewHostRpc,
    target: LiveFilesTarget,
    query: String,
): CoreValueResult<WorkspaceSearchContentsResult> {
    val params = JSONObject().put(
        "input",
        JSONObject().put("cwd", target.cwd).put("query", query.take(256)).put("limit", CONTENT_SEARCH_LIMIT)
            .put("caseSensitive", false).put("wholeWord", false).put("useRegex", false),
    )
    target.rawThreadId?.let { params.put("threadId", it) }
    target.machineRef?.let { params.put("machine", it) }
    return when (val res = rpc.performLiveViewRpc(target.transportEnvId, "workspace_search_contents", params, "crq-${UUID.randomUUID()}")) {
        is CoreValueResult.Failure -> res
        is CoreValueResult.Success -> CoreValueResult.Success(parseContentMatches(res.value))
    }
}

private fun parseContentMatches(rawJson: String): WorkspaceSearchContentsResult {
    val outer = runCatching { JSONObject(rawJson) }.getOrDefault(JSONObject())
    val root = outer.optJSONObject("workspaceSearchContents") ?: outer
    fun JSONArray?.objects(): List<JSONObject> = this?.let { array -> (0 until array.length()).mapNotNull(array::optJSONObject) }.orEmpty()
    return WorkspaceSearchContentsResult(
        matches = root.optJSONArray("matches").objects().filter { it.optString("path").isNotBlank() }.map { match ->
            WorkspaceSearchMatch(
                path = match.optString("path"),
                lineNumber = match.optInt("lineNumber", 1).coerceAtLeast(1),
                lineContent = match.optString("lineContent"),
                matchRanges = match.optJSONArray("matchRanges").objects().map { WorkspaceSearchMatchRange(it.optInt("start"), it.optInt("end")) },
            )
        },
        truncated = root.optBoolean("truncated"),
    )
}

private const val SNIPPET_MAX_LENGTH = 200
private const val SNIPPET_LEAD = 40

/** The part of a matched line a phone row can show, with the matches inside it (GOAT web `renderHighlightedLine`). */
internal data class ContentSnippet(val text: String, val highlights: List<IntRange>)

internal fun contentSnippet(match: WorkspaceSearchMatch): ContentSnippet {
    val line = match.lineContent
    val ranges = match.matchRanges.filter { it.start in line.indices && it.end > it.start }.sortedBy { it.start }
    val indent = line.length - line.trimStart().length
    val firstMatch = ranges.firstOrNull()?.start ?: indent
    var start = minOf(indent, firstMatch)
    if (line.length - start > SNIPPET_MAX_LENGTH && firstMatch - start > SNIPPET_LEAD) start = firstMatch - SNIPPET_LEAD
    var end = minOf(line.length, start + SNIPPET_MAX_LENGTH)
    // Never cut a surrogate pair in half.
    if (start > 0 && line[start].isLowSurrogate()) start--
    if (end < line.length && line[end].isLowSurrogate()) end--
    val lead = if (start > indent) "…" else ""
    val shift = lead.length - start
    return ContentSnippet(
        text = lead + line.substring(start, end) + if (end < line.length) "…" else "",
        highlights = ranges.mapNotNull { range ->
            val from = maxOf(range.start, start)
            val to = minOf(range.end, end)
            if (from < to) from + shift until to + shift else null
        },
    )
}

@Composable
internal fun FilesSearchModeSwitch(mode: FilesSearchMode, onSelect: (FilesSearchMode) -> Unit, modifier: Modifier = Modifier) {
    GoatSegmentedControl(
        options = filesCopy().let { tr -> FilesSearchMode.entries.map { tr(it.label) } },
        selectedIndex = mode.ordinal,
        onSelect = { onSelect(FilesSearchMode.entries[it]) },
        modifier = modifier,
    )
}

/** Matching lines grouped by file. Tapping one opens the file at that line. */
@Composable
internal fun FilesContentSearchPanel(
    state: FilesContentSearchState,
    onOpenMatch: (WorkspaceSearchMatch) -> Unit,
    onRetry: () -> Unit,
    onClear: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val matches = state.result.matches
    val tr = filesCopy()
    if (state.isSearching || state.errorMessage != null || matches.isEmpty()) {
        Column(modifier = modifier.padding(16.dp)) {
            when {
                state.isSearching -> GoatStateCard(
                    icon = Icons.Rounded.Search,
                    headline = tr("Searching file contents"),
                    detail = tr("Looking for \"${state.query}\"."),
                    isLoading = true,
                )
                state.errorMessage != null -> GoatStateCard(
                    icon = Icons.Rounded.Warning,
                    headline = tr("Search failed"),
                    detail = tr.message(state.errorMessage),
                    primaryLabel = stringResource(R.string.bot_roster_retry),
                    onPrimaryClick = onRetry,
                )
                else -> GoatStateCard(
                    icon = Icons.Rounded.Search,
                    headline = tr("No matches found"),
                    detail = if (state.result.truncated) {
                        tr("The search stopped before it read every file. Try a longer text.")
                    } else {
                        tr("No file contains \"${state.query}\".")
                    },
                    primaryLabel = stringResource(R.string.fleet_clear),
                    onPrimaryClick = onClear,
                )
            }
        }
        return
    }
    LazyColumn(contentPadding = PaddingValues(start = 8.dp, end = 8.dp, top = 8.dp, bottom = 88.dp), modifier = modifier.fillMaxSize()) {
        itemsIndexed(matches, key = { index, _ -> "content-match:$index" }) { index, match ->
            Column {
                if (matches.getOrNull(index - 1)?.path != match.path) {
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(start = 12.dp, end = 12.dp, top = 12.dp, bottom = 2.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        FileEntryTypeGlyph(name = match.path.substringAfterLast('/'))
                        Text(
                            text = match.path,
                            style = MaterialTheme.typography.titleSmall,
                            color = colors.foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.semantics { heading() },
                        )
                    }
                }
                ContentMatchRow(match, onClick = { onOpenMatch(match) })
            }
        }
        if (state.result.truncated) {
            item(key = "content-truncated") {
                Text(
                    text = stringResource(R.string.label_more_matches),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 12.dp),
                )
            }
        }
    }
}

@Composable
private fun ContentMatchRow(match: WorkspaceSearchMatch, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    val text = remember(match, colors) {
        val snippet = contentSnippet(match)
        buildAnnotatedString {
            append(snippet.text)
            snippet.highlights.forEach {
                addStyle(SpanStyle(background = colors.navSelectedIndicator, fontWeight = FontWeight.SemiBold), it.first, it.last + 1)
            }
        }
    }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(12.dp))
            .clickable(role = Role.Button, onClick = onClick)
            .heightIn(min = GoatTokens.MinTouchTarget)
            .padding(horizontal = 12.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Text(
            text = match.lineNumber.toString(),
            style = GoatTokens.MonoStyle,
            color = colors.foregroundMuted,
            textAlign = TextAlign.End,
            modifier = Modifier.width(38.dp),
        )
        Text(
            text = text,
            style = GoatTokens.MonoStyle,
            color = colors.foreground,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
    }
}
