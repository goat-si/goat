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

/** RN features/library/HostMemoryBrowser.tsx:126-687 and workspace/LibraryTabScreen.tsx:635-697. */
@Composable
fun MemoryBrowser(client: GoatMemoryClient?, environmentId: String?, machine: String?, connected: Boolean, supported: Boolean?, botNotes: Boolean, query: String, onBrowseFiles: () -> Unit, onPair: () -> Unit, backEnabled: Boolean = true, notesConnected: Boolean = connected) {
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
        if (showHeader && reader != MemoryReader.Closed) {
            TextButton(onClick = controller::closeReader, modifier = Modifier.semantics { contentDescription = "Back to memory list" }) { Text("‹  Memory") }
        } else if (showHeader && folder != null && query.isBlank()) {
            TextButton(onClick = { folder = null }, modifier = Modifier.semantics { contentDescription = "Back to all memory folders" }) { Text("‹  All memory · $folder") }
        }
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        when {
            environmentId == null -> if (machine != null) Text("Memory is not available for this machine.") else MemoryCard("Memory lives on your machine", "Pair a machine to view workspace folders and machine memory.") { Button(onClick = onPair) { Text("Scan QR code") } }
            !connected -> MemoryCard("Connect to $machine to browse memory", "Memory files in ~/.goat2/memory become available once this machine reconnects.") {}
            supported == false || state == MemoryLoad.Unavailable -> MemoryCard("Memory is managed on $machine", "Remote memory browsing is not enabled on this host. Switch to Files to inspect workspace folders.") {
                OutlinedButton(onClick = onBrowseFiles) { Text("Browse files") }
                if (supported != false) OutlinedButton(onClick = controller::load) { Text("Retry") }
            }
            state is MemoryLoad.Loading -> MemoryCard("Loading host memory...", null) { CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp) }
            state is MemoryLoad.Error -> MemoryCard("Could not load memory", (state as MemoryLoad.Error).message) {
                Button(onClick = controller::load) { Text("Retry") }; OutlinedButton(onClick = onBrowseFiles) { Text("Browse files") }
            }
            reader != MemoryReader.Closed -> {
                val r = reader
                val file = when (r) { is MemoryReader.Loading -> r.file; is MemoryReader.Error -> r.file; is MemoryReader.Ready -> r.file; else -> error("closed") }
                val readView = (r as? MemoryReader.Ready)?.let { prepareMemoryReadView(it.document.content) }
                val title = file.title?.takeIf { it.isNotBlank() } ?: readView?.title
                Card { Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    title?.let { Text(it, style = MaterialTheme.typography.titleMedium) }
                    Text(file.path, style = MaterialTheme.typography.bodySmall)
                    when (r) {
                        is MemoryReader.Loading -> Text("Opening file...")
                        is MemoryReader.Error -> { Text(r.message); Button(onClick = { controller.open(file) }) { Text("Retry") } }
                        is MemoryReader.Ready -> { Text(memoryBytes(r.document.bytes), style = MaterialTheme.typography.bodySmall); MemoryReadContent(readView!!) }
                        else -> Unit
                    }
                } }
            }
            state is MemoryLoad.Ready -> {
                val ready = state as MemoryLoad.Ready
                val total = ready.status?.fileCount ?: ready.files.size
                Card { Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp), horizontalArrangement = Arrangement.SpaceBetween) {
                    Text("$total memory ${if (total == 1) "file" else "files"}" + (if (ready.status?.syncEnabled == true) "   Sync on" else "") + (ready.status?.conflictCount?.takeIf { it > 0 }?.let { "   $it ${if (it == 1) "conflict" else "conflicts"}" } ?: ""), modifier = Modifier.weight(1f).padding(vertical = 16.dp), style = MaterialTheme.typography.bodySmall)
                    TextButton(onClick = controller::load, modifier = Modifier.semantics { contentDescription = "Refresh memory" }) { Text("Refresh") }
                } }
                val rows = memoryRows(ready.files, folder, query)
                if (rows.isEmpty()) {
                    if (query.isNotBlank()) MemoryCard("No matching memory files", "No memory entries match \"${query.trim()}\".") {}
                    else MemoryCard("No memory files yet", "Memories saved on $machine in ~/.goat2/memory will appear here.") { OutlinedButton(onClick = controller::load, modifier = Modifier.semantics { contentDescription = "Refresh memory" }) { Text("Refresh") }; OutlinedButton(onClick = onBrowseFiles) { Text("Browse files") } }
                } else rows.forEach { row ->
                    val f = row.file
                    Surface(onClick = { if (f == null) folder = row.name else controller.open(f) }, modifier = Modifier.semantics { contentDescription = if (f == null) row.name else if (row.secondary == null) f.path else "${row.name}, ${f.path}" }) {
                        ListItem(headlineContent = { Text(row.name) }, supportingContent = { Text(if (f == null) "${row.count} ${if (row.count == 1) "file" else "files"}" else listOfNotNull(row.secondary, memoryBytes(f.bytes) + if (f.hasConflict) " · Conflict" else "").joinToString("\n")) }, leadingContent = { Icon(if (f == null) Icons.Rounded.Folder else Icons.Rounded.Description, contentDescription = null) })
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
    Card(Modifier.fillMaxWidth()) { Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(title, style = MaterialTheme.typography.titleMedium)
        if (description != null) Text(description, style = MaterialTheme.typography.bodyMedium)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), content = actions)
    } }
}
