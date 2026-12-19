package si.goat.mobile.ui.features.library

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.Folder
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalContext
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.ime
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.core.*

/** RN features/workspace/LibraryTabScreen.tsx:325-334. */
@Composable
fun LibraryTabHeaderTrailing(state: LibrarySearchState) {
    val current by state.snapshot.collectAsStateWithLifecycle()
    IconButton(onClick = state::toggleSearch) {
        Icon(if (current.searchOpen) Icons.Rounded.Close else Icons.Rounded.Search, contentDescription = "Filter library")
    }
}

/** RN features/workspace/LibraryTabScreen.tsx:232-248,335-448,547-627. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun LibraryScreen(
    coreClient: GoatCoreClient,
    search: LibrarySearchState,
    onOpenPairing: () -> Unit,
    fleetSelection: FleetSelectionSource? = null,
    remoteMachines: Map<String, String> = emptyMap(),
    onOpenMachinePicker: (((String) -> Unit) -> Unit)? = null,
    onOpenProjectFiles: ((LibraryProject) -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val current by search.snapshot.collectAsStateWithLifecycle()
    val workspace by coreClient.workspace.collectAsStateWithLifecycle()
    val library = coreClient as? GoatLibraryClient
    val capabilities by (library?.libraryPhoneCapabilities ?: remember { kotlinx.coroutines.flow.MutableStateFlow(emptyMap()) }).collectAsStateWithLifecycle()
    val projects by (library?.libraryProjects ?: remember { kotlinx.coroutines.flow.MutableStateFlow(emptyList()) }).collectAsStateWithLifecycle()
    val hosts = workspace.hosts
    val context = LocalContext.current
    val preferences = remember(context) { context.getSharedPreferences("library", android.content.Context.MODE_PRIVATE) }
    val selection = remember { LibraryMachineSelection(preferences.getString("goat.library.machine.v1", null)) }
    val fallbackId = remember { kotlinx.coroutines.flow.MutableStateFlow<String?>(null) }
    val fallbackRevision = remember { kotlinx.coroutines.flow.MutableStateFlow(0L) }
    val sharedId by (fleetSelection?.selectedMachineId ?: fallbackId).collectAsStateWithLifecycle()
    val revision by (fleetSelection?.selectionRevision ?: fallbackRevision).collectAsStateWithLifecycle()
    var selectionVersion by remember { mutableIntStateOf(0) }
    val activeId = remember(hosts, sharedId, revision, selectionVersion, remoteMachines) {
        selection.resolve(sharedId ?: hosts.firstOrNull { it.isActive }?.id, revision, hosts.map { it.id }, remoteMachines.keys)
    }
    val host = hosts.firstOrNull { it.id == activeId }
    val remoteName = activeId?.let { remoteMachines[it] }
    val machineProjects = projects.filter { it.environmentId == activeId }
    val filtered = filterLibraryProjects(machineProjects, current.query)
    val keyboard = LocalSoftwareKeyboardController.current
    val keyboardVisible = WindowInsets.ime.getBottom(LocalDensity.current) > 0
    BackHandler(enabled = current.searchOpen) {
        if (keyboardVisible) keyboard?.hide() else search.toggleSearch()
    }
    Column(modifier = modifier.fillMaxSize()) {
        if (current.searchOpen) {
            OutlinedTextField(
                value = current.query,
                onValueChange = { search.query = it },
                modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp).semantics { contentDescription = current.segment.searchLabel },
                placeholder = { Text(current.segment.placeholder) },
                singleLine = true,
                leadingIcon = { Icon(Icons.Rounded.Search, contentDescription = null) },
                trailingIcon = if (current.query.isNotEmpty()) ({
                    IconButton(onClick = { search.query = "" }) { Icon(Icons.Rounded.Close, contentDescription = "Clear search") }
                }) else null,
            )
        }
        SingleChoiceSegmentedButtonRow(modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp)) {
            LibrarySegment.entries.forEachIndexed { index, segment ->
                SegmentedButton(selected = current.segment == segment, onClick = { search.segment = segment }, shape = SegmentedButtonDefaults.itemShape(index, LibrarySegment.entries.size)) { Text(segment.title) }
            }
        }
        val label = host?.name ?: remoteName ?: "No machine"
        val path = when (current.segment) {
            LibrarySegment.MEMORY -> "~/.goat2/memory"
            LibrarySegment.ARTIFACTS -> "Artifacts"
            LibrarySegment.FILES -> machineProjects.firstOrNull()?.workspaceRoot ?: "No workspace"
        }
        Row(modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp), horizontalArrangement = Arrangement.SpaceBetween) {
            Text("$path · $label", modifier = Modifier.weight(1f), maxLines = 1, style = MaterialTheme.typography.bodySmall)
            if (host == null && remoteName == null) AssistChip(onClick = onOpenPairing, label = { Text("Pair machine") })
            else if (hosts.size + remoteMachines.size > 1 && onOpenMachinePicker != null) AssistChip(onClick = { onOpenMachinePicker { id ->
                val browsable = hosts.any { it.id == id }
                selection.choose(id, revision, browsable)
                if (browsable) preferences.edit().putString("goat.library.machine.v1", id).apply()
                selectionVersion++
            } }, label = { Text(label) }, trailingIcon = { Icon(Icons.Rounded.ExpandMore, contentDescription = null) }, modifier = Modifier.semantics { contentDescription = "Library machine, ${label}. Double tap to change." })
            else Surface(shape = RoundedCornerShape(50), color = MaterialTheme.colorScheme.surfaceVariant) {
                Text(label, modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp), style = MaterialTheme.typography.labelLarge)
            }
        }
        when (current.segment) {
            LibrarySegment.FILES -> LibraryFiles(filtered, machineProjects.size, host?.name, remoteName != null, current.query, workspace.isLoading, onOpenPairing, onOpenProjectFiles)
            LibrarySegment.MEMORY -> Box(Modifier.weight(1f)) {
                val caps = activeId?.let { capabilities[it] }
                MemoryBrowser(coreClient as? GoatMemoryClient, host?.id, host?.name ?: remoteName, host?.isOnline == true && (library == null || caps?.supportsHostMemory != null), if (library == null) false else caps?.supportsHostMemory, caps?.supportsBotNotes == true, current.query, { search.segment = LibrarySegment.FILES }, onOpenPairing, !current.searchOpen, host?.isOnline == true)
            }
            LibrarySegment.ARTIFACTS -> Box(Modifier.weight(1f))
        }
    }
}

/** RN features/workspace/LibraryTabScreen.tsx:547-627. */
@Composable
private fun LibraryFiles(filtered: List<LibraryProject>, count: Int, machine: String?, remote: Boolean, query: String, loading: Boolean, onPair: () -> Unit, onOpen: ((LibraryProject) -> Unit)?) {
    LazyColumn(contentPadding = PaddingValues(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (loading) items(3) {
            Row(Modifier.fillMaxWidth().height(54.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Surface(Modifier.size(36.dp), shape = RoundedCornerShape(50), color = MaterialTheme.colorScheme.surfaceVariant) {}
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Surface(Modifier.fillMaxWidth(.5f).height(12.dp), shape = RoundedCornerShape(50), color = MaterialTheme.colorScheme.surfaceVariant) {}
                    Surface(Modifier.fillMaxWidth(.75f).height(12.dp), shape = RoundedCornerShape(50), color = MaterialTheme.colorScheme.surfaceVariant) {}
                }
            }
        }
        else if (filtered.isNotEmpty()) items(filtered, key = { it.environmentId + ":" + it.projectId }) { project ->
            val row: @Composable () -> Unit = {
                ListItem(headlineContent = { Text(project.projectName) }, supportingContent = { Text("${project.workspaceRoot} · ${project.threadCount} ${if (project.threadCount == 1) "thread" else "threads"}") }, leadingContent = { Icon(Icons.Rounded.Folder, contentDescription = null) })
            }
            if (onOpen != null) Surface(onClick = { onOpen(project) }, modifier = Modifier.semantics { contentDescription = "Browse ${project.projectName}" }) { row() }
            else row()
        } else item {
            when (libraryFilesEmptyState(machine != null, remote, count, query)) {
                FilesEmptyState.REMOTE -> Text("Files are not available for this machine.")
                else -> Card(modifier = Modifier.fillMaxWidth()) {
                    Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        when (libraryFilesEmptyState(machine != null, remote, count, query)) {
                            FilesEmptyState.NO_MATCH -> { Text("No matching folders", style = MaterialTheme.typography.titleMedium); Text("No workspace folders match “${query.trim()}”.") }
                            FilesEmptyState.EMPTY -> { Text("No workspace folders yet", style = MaterialTheme.typography.titleMedium); Text("Projects opened on $machine will appear here.") }
                            FilesEmptyState.PAIR -> { Text("Pair a machine to browse files", style = MaterialTheme.typography.titleMedium); Text("Scan your desktop QR code to inspect workspace folders and files from your phone."); Button(onClick = onPair) { Text("Scan QR code") } }
                            FilesEmptyState.REMOTE -> Unit
                        }
                    }
                }
            }
        }
    }
}
