package si.goat.mobile.features.library.memory

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.rounded.Folder
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.features.library.GoatMemoryClient
import si.goat.mobile.designsystem.components.GoatLibraryCard
import si.goat.mobile.designsystem.components.GoatSpinner
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

/** RN features/library/HostMemoryBrowser.tsx:126-687 and workspace/LibraryTabScreen.tsx:635-697. */
@Composable
fun MemoryBrowser(client: GoatMemoryClient?, environmentId: String?, machine: String?, connected: Boolean, supported: Boolean?, botNotes: Boolean, query: String, onBrowseFiles: () -> Unit, onPair: (() -> Unit)?, backEnabled: Boolean = true, notesConnected: Boolean = connected, rootPath: String? = null, onRootPath: (String) -> Unit = {}) {
    val tr = appCopy()
    val scope = rememberCoroutineScope()
    val controller = remember(environmentId, client) { MemoryController(client, environmentId, scope) }
    val state = controller.state
    val reader = controller.reader
    val colors = GoatTheme.colors
    var folder by remember(environmentId) { mutableStateOf<String?>(null) }
    LaunchedEffect(environmentId, connected, supported, client) { if (connected && supported != false) controller.load() }
    val currentOnRootPath by rememberUpdatedState(onRootPath)
    LaunchedEffect(state) { (state as? MemoryLoad.Ready)?.status?.rootPath?.let { currentOnRootPath(it) } }
    DisposableEffect(controller, connected, supported) { onDispose { controller.cancel() } }
    BackHandler(enabled = backEnabled && (reader != MemoryReader.Closed || (folder != null && query.isBlank()))) {
        if (reader != MemoryReader.Closed) controller.closeReader() else folder = null
    }
    Column(Modifier.fillMaxSize()) {
        val showHeader = environmentId != null && connected && supported != false && state is MemoryLoad.Ready
        val backToMemory = libraryText("Back to memory list")
        val backToFolders = libraryText("Back to all memory folders")
        if (showHeader && reader != MemoryReader.Closed) {
            TextButton(onClick = controller::closeReader, modifier = Modifier.semantics { contentDescription = backToMemory }) { Text("‹  ${libraryText("Memory")}") }
        } else if (showHeader && folder != null && query.isBlank()) {
            TextButton(onClick = { folder = null }, modifier = Modifier.semantics { contentDescription = backToFolders }) { Text("‹  ${libraryText("All memory")} · $folder") }
        }
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        when {
            environmentId == null -> if (machine != null) Text(libraryText("Memory is not available for this machine.")) else if (onPair != null) MemoryCard("Memory lives on your machine", "Pair a machine to view workspace folders and machine memory.") { Button(onClick = onPair) { Text(libraryText("Scan QR code")) } }
            !connected -> MemoryCard(libraryFormat("Connect to {machine} to browse memory", "machine" to machine.orEmpty()), if (rootPath == null) "Memory files become available once this machine reconnects." else libraryFormat("Memory files in {path} become available once this machine reconnects.", "path" to memoryRootLabel(rootPath))) {}
            supported == false || state == MemoryLoad.Unavailable -> MemoryCard(libraryFormat("Memory is managed on {machine}", "machine" to machine.orEmpty()), "Remote memory browsing is not enabled on this host. Switch to Files to inspect workspace folders.") {
                OutlinedButton(onClick = onBrowseFiles) { Text(libraryText("Browse files")) }
                if (supported != false) OutlinedButton(onClick = controller::load) { Text(libraryText("Retry")) }
            }
            state is MemoryLoad.Loading -> MemoryCard(tr("Loading host memory..."), null) { GoatSpinner(Modifier.size(20.dp), strokeWidth = 2.dp) }
            state is MemoryLoad.Error -> MemoryCard(tr("Could not load memory"), (state as MemoryLoad.Error).message) {
                Button(onClick = controller::load) { Text(libraryText("Retry")) }; OutlinedButton(onClick = onBrowseFiles) { Text(libraryText("Browse files")) }
            }
            reader != MemoryReader.Closed -> {
                val r = reader
                val file = when (r) { is MemoryReader.Loading -> r.file; is MemoryReader.Error -> r.file; is MemoryReader.Ready -> r.file; else -> error("closed") }
                val readView = (r as? MemoryReader.Ready)?.let { prepareMemoryReadView(it.document.content) }
                val title = file.title?.takeIf { it.isNotBlank() } ?: readView?.title
                GoatLibraryCard { Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    title?.let { Text(it, style = MaterialTheme.typography.titleMedium) }
                    Text(file.path, style = MaterialTheme.typography.bodySmall)
                    when (r) {
                        is MemoryReader.Loading -> Text(libraryText("Opening file..."))
                        is MemoryReader.Error -> { Text(libraryText(r.message)); Button(onClick = { controller.open(file) }) { Text(libraryText("Retry")) } }
                        is MemoryReader.Ready -> { Text(memoryBytes(r.document.bytes), style = MaterialTheme.typography.bodySmall); MemoryReadContent(readView!!) }
                        else -> Unit
                    }
                } }
            }
            state is MemoryLoad.Ready -> {
                val ready = state as MemoryLoad.Ready
                val total = ready.status?.fileCount ?: ready.files.size
                val countLabel = if (total == 1) libraryText("1 memory file") else libraryFormat("{count} memory files", "count" to total.toString())
                val syncLabel = if (ready.status?.syncEnabled == true) "   ${libraryText("Sync on")}" else ""
                val conflicts = ready.status?.conflictCount ?: 0
                val conflictLabel = if (conflicts == 0) "" else "   " + if (conflicts == 1) libraryText("1 conflict") else libraryFormat("{count} conflicts", "count" to conflicts.toString())
                val refreshLabel = libraryText("Refresh memory")
                Surface(
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(16.dp),
                    color = colors.card,
                    contentColor = colors.foreground,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(start = 14.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = countLabel + syncLabel + conflictLabel,
                            modifier = Modifier.weight(1f).padding(vertical = 8.dp),
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foreground,
                        )
                        IconButton(
                            onClick = controller::load,
                            modifier = Modifier.size(GoatTokens.MinTouchTarget),
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.Refresh,
                                contentDescription = refreshLabel,
                                tint = colors.foregroundMuted,
                                modifier = Modifier.size(18.dp),
                            )
                        }
                    }
                }
                val rows = memoryRows(ready.files, folder, query)
                if (rows.isEmpty()) {
                    if (query.isNotBlank()) MemoryCard("No matching memory files", libraryFormat("No memory entries match \"{query}\".", "query" to query.trim())) {}
                    else MemoryCard("No memory files yet", (ready.status?.rootPath ?: rootPath).let { root -> if (root == null) libraryFormat("Memories saved on {machine} will appear here.", "machine" to machine.orEmpty()) else libraryFormat("Memories saved on {machine} in {path} will appear here.", "machine" to machine.orEmpty(), "path" to memoryRootLabel(root)) }) { OutlinedButton(onClick = controller::load, modifier = Modifier.semantics { contentDescription = refreshLabel }) { Text(libraryText("Refresh")) }; OutlinedButton(onClick = onBrowseFiles) { Text(libraryText("Browse files")) } }
                } else {
                    Column(Modifier.fillMaxWidth()) {
                        rows.forEach { row ->
                            val f = row.file
                            val folderCount = if (row.count == 1) libraryText("1 file") else libraryFormat("{count} files", "count" to row.count.toString())
                            val conflict = if (f?.hasConflict == true) " · ${libraryText("Conflict")}" else ""
                            MemoryFlatRow(
                                title = row.name,
                                detail = if (f == null) folderCount else listOfNotNull(row.secondary, memoryBytes(f.bytes) + conflict).joinToString("\n"),
                                isFolder = f == null,
                                contentDescription = if (f == null) row.name else if (row.secondary == null) f.path else "${row.name}, ${f.path}",
                                onClick = { if (f == null) folder = row.name else controller.open(f) },
                            )
                        }
                    }
                }
            }
        }
        if (environmentId != null && botNotes && reader == MemoryReader.Closed) BotMemoryFooter(client, environmentId, notesConnected)
        }
    }
}

/** Flat memory folder/file row matching RN HostMemoryBrowser.tsx:580-632 (no per-row rounded bordered box). */
@Composable
private fun MemoryFlatRow(
    title: String,
    detail: String,
    isFolder: Boolean,
    contentDescription: String,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 54.dp)
            .clip(RoundedCornerShape(12.dp))
            .clickable(role = Role.Button, onClick = onClick)
            .semantics { this.contentDescription = contentDescription }
            .padding(horizontal = 4.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Icon(
            imageVector = if (isFolder) Icons.Rounded.Folder else Icons.Outlined.Description,
            contentDescription = null,
            tint = colors.foreground,
            modifier = Modifier.size(18.dp),
        )
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                text = title,
                style = MaterialTheme.typography.bodyLarge.copy(fontSize = 16.sp, fontWeight = FontWeight.Medium),
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                text = detail,
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
        }
        Icon(
            imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
            contentDescription = null,
            tint = colors.foregroundTertiary,
            modifier = Modifier.size(18.dp),
        )
    }
}

/** RN features/library/HostMemoryBrowser.tsx:270-398, 570-679. */
@Composable
private fun MemoryCard(title: String, description: String?, actions: @Composable RowScope.() -> Unit) {
    GoatLibraryCard { Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(libraryText(title), style = MaterialTheme.typography.titleMedium)
        if (description != null) Text(libraryText(description), style = MaterialTheme.typography.bodyMedium)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), content = actions)
    } }
}
