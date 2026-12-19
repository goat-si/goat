package si.goat.mobile.ui.features.library

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Folder
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.*
import si.goat.mobile.ui.components.GoatLibraryCard
import si.goat.mobile.ui.components.GoatLibraryRow

/** RN features/library/HostMemoryBrowser.tsx:126-687 and workspace/LibraryTabScreen.tsx:635-697. */
@Composable
fun MemoryBrowser(client: GoatMemoryClient?, environmentId: String?, machine: String?, connected: Boolean, supported: Boolean?, botNotes: Boolean, query: String, onBrowseFiles: () -> Unit, onPair: (() -> Unit)?, backEnabled: Boolean = true, notesConnected: Boolean = connected) {
    val scope = rememberCoroutineScope()
    val controller = remember(environmentId, client) { MemoryController(client, environmentId, scope) }
    val state = controller.state
    val reader = controller.reader
    var folder by remember(environmentId) { mutableStateOf<String?>(null) }
    LaunchedEffect(environmentId, connected, supported, client) { if (connected && supported != false) controller.load() }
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
            !connected -> MemoryCard(libraryFormat("Connect to {machine} to browse memory", "machine" to machine.orEmpty()), "Memory files in ~/.goat2/memory become available once this machine reconnects.") {}
            supported == false || state == MemoryLoad.Unavailable -> MemoryCard(libraryFormat("Memory is managed on {machine}", "machine" to machine.orEmpty()), "Remote memory browsing is not enabled on this host. Switch to Files to inspect workspace folders.") {
                OutlinedButton(onClick = onBrowseFiles) { Text(libraryText("Browse files")) }
                if (supported != false) OutlinedButton(onClick = controller::load) { Text(libraryText("Retry")) }
            }
            state is MemoryLoad.Loading -> MemoryCard("Loading host memory...", null) { CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp) }
            state is MemoryLoad.Error -> MemoryCard("Could not load memory", (state as MemoryLoad.Error).message) {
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
                GoatLibraryCard { Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp), horizontalArrangement = Arrangement.SpaceBetween) {
                    Text(countLabel + syncLabel + conflictLabel, modifier = Modifier.weight(1f).padding(vertical = 16.dp), style = MaterialTheme.typography.bodySmall)
                    TextButton(onClick = controller::load, modifier = Modifier.semantics { contentDescription = refreshLabel }) { Text(libraryText("Refresh")) }
                } }
                val rows = memoryRows(ready.files, folder, query)
                if (rows.isEmpty()) {
                    if (query.isNotBlank()) MemoryCard("No matching memory files", libraryFormat("No memory entries match \"{query}\".", "query" to query.trim())) {}
                    else MemoryCard("No memory files yet", libraryFormat("Memories saved on {machine} in ~/.goat2/memory will appear here.", "machine" to machine.orEmpty())) { OutlinedButton(onClick = controller::load, modifier = Modifier.semantics { contentDescription = refreshLabel }) { Text(libraryText("Refresh")) }; OutlinedButton(onClick = onBrowseFiles) { Text(libraryText("Browse files")) } }
                } else rows.forEach { row ->
                    val f = row.file
                    val folderCount = if (row.count == 1) libraryText("1 file") else libraryFormat("{count} files", "count" to row.count.toString())
                    val conflict = if (f?.hasConflict == true) " · ${libraryText("Conflict")}" else ""
                    GoatLibraryRow(title = row.name, detail = if (f == null) folderCount else listOfNotNull(row.secondary, memoryBytes(f.bytes) + conflict).joinToString("\n"), onClick = { if (f == null) folder = row.name else controller.open(f) }, modifier = Modifier.semantics { contentDescription = if (f == null) row.name else if (row.secondary == null) f.path else "${row.name}, ${f.path}" }) {
                        Icon(if (f == null) Icons.Rounded.Folder else Icons.Rounded.Description, contentDescription = null)
                    }
                }
            }
        }
        if (environmentId != null && botNotes && reader == MemoryReader.Closed) BotMemoryFooter(client, environmentId, notesConnected)
        }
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
