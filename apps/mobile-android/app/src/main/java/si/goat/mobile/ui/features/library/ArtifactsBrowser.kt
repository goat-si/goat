package si.goat.mobile.ui.features.library

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.Public
import androidx.compose.material.icons.rounded.Image
import androidx.compose.material.icons.rounded.AccountTree
import androidx.compose.material.icons.rounded.BarChart
import androidx.compose.material.icons.rounded.Code
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.Star
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.core.ArtifactRecord
import si.goat.mobile.core.GoatArtifactsClient
import si.goat.mobile.core.ArtifactCache
import si.goat.mobile.ui.components.GoatFilterPill
import si.goat.mobile.ui.components.GoatLibraryCard
import si.goat.mobile.ui.components.GoatLibraryRow
import si.goat.mobile.ui.components.GoatLibrarySectionHeader
import si.goat.mobile.ui.components.GoatLibraryIcon

/** RN features/artifacts/ArtifactsBrowser.tsx:205-220, 821-925. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ArtifactsBrowser(client: GoatArtifactsClient?, environmentId: String?, machine: String?, connected: Boolean,
                     remote: Boolean, query: String, onPair: (() -> Unit)?,
                     onOpen: ((String, String, ArtifactRecord, Boolean) -> Unit)?, cache: ArtifactCache? = null) {
    val scope = rememberCoroutineScope()
    val controller = remember(client, environmentId, cache) { ArtifactsListController(client, environmentId, scope, cache) }
    val state by controller.state.collectAsStateWithLifecycle()
    val records = state.records
    val failure = state.failed
    val failureMessage = state.failureMessage
    var kind by remember(environmentId) { mutableStateOf("all") }
    LaunchedEffect(controller, connected) { controller.load(connected) }
    LaunchedEffect(controller, cache) {
        cache?.invalidation?.collect { if (it != cache.generation) controller.invalidate() }
    }
    DisposableEffect(controller) { onDispose { controller.cancel() } }
    LazyColumn(contentPadding = PaddingValues(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        when {
            environmentId == null -> item {
                if (remote) Text(libraryText("Artifacts are not available for this machine."))
                else if (onPair != null) GoatLibraryCard { Column(Modifier.padding(20.dp)) {
                    Text(libraryText("Artifacts live on your machine"), style = MaterialTheme.typography.titleMedium)
                    Text(libraryText("Pair a machine to read the pages, diagrams and reports your agents saved there."))
                    Button(onClick = onPair) { Text(libraryText("Scan QR code")) }
                } }
            }
            failure && state.denied -> item { Text(libraryText("Could not load artifacts")) }
            failure -> item { GoatLibraryCard { Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(if (connected) libraryText("Could not load artifacts") else libraryFormat("Connect to {machine} to browse artifacts", "machine" to machine.orEmpty()), style = MaterialTheme.typography.titleMedium)
                if (failureMessage.isNotEmpty() || connected) Text(libraryText(failureMessage.ifEmpty { "Try again in a moment." }))
                if (connected) Button(onClick = { controller.load(connected) }) { Text(libraryText("Retry")) }
            } } }
            records == null -> item { CircularProgressIndicator() }
            else -> {
                item {
                    val source = if (state.cached && state.savedAtMs != null) {
                        libraryFormat("Cached copy · {time}", "time" to java.text.DateFormat.getDateTimeInstance().format(java.util.Date(state.savedAtMs!!)))
                    } else libraryText(if (state.cached) "Cached copy" else "Live")
                    Text(source, style = MaterialTheme.typography.labelSmall)
                }
                item { FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    listOf("all" to "All", "html" to "HTML", "markdown" to "Markdown", "svg" to "SVG", "mermaid" to "Mermaid", "chart_json" to "Chart", "code" to "Code").forEach { (value, label) ->
                        GoatFilterPill(label = libraryText(label), selected = kind == value, onClick = { kind = value })
                    }
                } }
                val groups = groupLibraryArtifacts(records!!, query, kind)
                if (groups.pinned.isEmpty() && groups.recent.isEmpty()) item { GoatLibraryCard { Column(Modifier.padding(20.dp)) {
                    Text(libraryText(if (query.isNotBlank() || kind != "all") "No matching artifacts" else "No artifacts yet"), style = MaterialTheme.typography.titleMedium)
                    Text(libraryFormat("Pages, diagrams and reports your agents save on {machine} show up here.", "machine" to machine.orEmpty()))
                } } }
                listOf("Pinned" to groups.pinned, "Recent" to groups.recent).forEach { (title, entries) ->
                    if (entries.isNotEmpty()) {
                        item { GoatLibrarySectionHeader(libraryText(title)) }
                        items(entries, key = { it.id }) { artifact ->
                            val openLabel = libraryFormat("Open {title}", "title" to artifact.title)
                            val detail = libraryFormat("v{version} · {kind} · {source}", "version" to artifact.latestVersion.toString(), "kind" to artifactKindLabel(artifact.kind), "source" to libraryText(if (state.cached) "Cached copy" else "Live"))
                            GoatLibraryRow(artifact.title, detail,
                                modifier = if (onOpen == null) Modifier else Modifier.semantics { contentDescription = openLabel },
                                onClick = onOpen?.let { open -> { open(environmentId, machine.orEmpty(), artifact, false) } },
                                trailing = ({
                                    if (artifact.starred) Icon(Icons.Rounded.Star, contentDescription = null, modifier = Modifier.size(14.dp))
                                    Icon(Icons.Rounded.ChevronRight, contentDescription = null, modifier = Modifier.size(16.dp))
                                    if (onOpen != null) IconButton(onClick = { onOpen(environmentId, machine.orEmpty(), artifact, true) }) { Icon(Icons.Rounded.MoreHoriz, contentDescription = "More options") }
                                })) {
                                GoatLibraryIcon(artifactKindIcon(artifact.kind))
                            }
                        }
                    }
                }
            }
        }
    }
}

/** RN features/artifacts/ArtifactsBrowser.tsx:146-155. */
@Composable
internal fun artifactKindLabel(kind: String): String = libraryText(when (kind) {
    "html" -> "HTML"; "markdown" -> "Markdown"; "svg" -> "SVG"; "mermaid" -> "Mermaid"; "chart_json" -> "Chart"; "code" -> "Code"; else -> kind
})

/** RN features/artifacts/artifactsModel.ts:142-153. */
private fun artifactKindIcon(kind: String) = when (kind) {
    "html" -> Icons.Rounded.Public
    "markdown" -> Icons.Rounded.Description
    "svg" -> Icons.Rounded.Image
    "mermaid" -> Icons.Rounded.AccountTree
    "chart_json" -> Icons.Rounded.BarChart
    else -> Icons.Rounded.Code
}
