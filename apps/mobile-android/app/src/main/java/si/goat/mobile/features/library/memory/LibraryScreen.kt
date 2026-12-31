package si.goat.mobile.features.library.memory

import si.goat.mobile.designsystem.components.requestFocusWhenShown
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.runtime.LaunchedEffect
import si.goat.mobile.designsystem.components.GoatSearchClearButton
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.runtime.setValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.getValue
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.Folder
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalContext
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.ime
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.core.transport.FleetMachine
import si.goat.mobile.core.transport.FleetSelectionStore
import si.goat.mobile.core.transport.FleetStatus
import si.goat.mobile.features.bots.GoatBotLibraryClient
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.library.GoatLibraryClient
import si.goat.mobile.features.library.GoatMemoryClient
import si.goat.mobile.features.library.LibraryProject
import si.goat.mobile.core.transport.fleetMachines
import si.goat.mobile.designsystem.components.fittingLabelStyle
import si.goat.mobile.designsystem.components.GoatLibraryCard
import si.goat.mobile.designsystem.components.GoatLibraryRow
import si.goat.mobile.designsystem.components.GoatFilterPill
import si.goat.mobile.designsystem.components.GoatLibraryChip
import si.goat.mobile.designsystem.components.fleet.FleetSwitcherSheet
import si.goat.mobile.designsystem.components.fleet.rememberFleetSelectionStore
import si.goat.mobile.designsystem.l10n.appCopy

/** RN features/workspace/LibraryTabScreen.tsx:325-334. */
@Composable
fun LibraryTabHeaderTrailing(state: LibrarySearchState) {
    val current by state.snapshot.collectAsStateWithLifecycle()
    IconButton(onClick = state::toggleSearch) {
        Icon(if (current.searchOpen) Icons.Rounded.Close else Icons.Rounded.Search, contentDescription = libraryText("Filter library"))
    }
}

/** RN features/workspace/LibraryTabScreen.tsx:232-248,335-448,547-627. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun LibraryScreen(
    coreClient: GoatCoreClient,
    search: LibrarySearchState,
    onOpenPairing: (() -> Unit)?,
    fleetSelection: FleetSelectionStore = rememberFleetSelectionStore(),
    remoteMachines: Map<String, String> = emptyMap(),
    onOpenProjectFiles: ((LibraryProject) -> Unit)? = null,
    artifactRefreshKey: Int = 0,
    onOpenArtifact: (String, String, String, Boolean) -> Unit,
    modifier: Modifier = Modifier,
) {
    val current by search.snapshot.collectAsStateWithLifecycle()
    val searchAccessibility = libraryText(current.segment.searchLabel)
    val workspace by coreClient.workspace.collectAsStateWithLifecycle()
    val library = coreClient as? GoatLibraryClient
    val capabilities by (library?.libraryPhoneCapabilities ?: remember { kotlinx.coroutines.flow.MutableStateFlow(emptyMap()) }).collectAsStateWithLifecycle()
    val projects by (library?.libraryProjects ?: remember { kotlinx.coroutines.flow.MutableStateFlow(emptyList()) }).collectAsStateWithLifecycle()
    val hosts = workspace.hosts
    val context = LocalContext.current
    val preferences = remember(context) { context.getSharedPreferences("library", android.content.Context.MODE_PRIVATE) }
    val selection = remember { LibraryMachineSelection(preferences.getString("goat.library.machine.v1", null)) }
    val fleet = fleetSelection
    val fleetState by fleet.stateFlow.collectAsStateWithLifecycle()
    val sharedId = fleetState.selectedMachineId
    val revision = fleetState.selectionRevision
    /** Folder of the memory of each computer that said it. It stays known while that computer is away. */
    val memoryRoots = rememberSaveable(saver = memoryRootsSaver) { mutableStateMapOf<String, String>() }
    var pickerOpen by remember { mutableStateOf(false) }
    var selectionVersion by remember { mutableIntStateOf(0) }
    val activity = workspace.threads.groupBy { it.environmentId }.mapValues { (_, threads) -> threads.maxOf { it.updatedEpochMs } }
    val activeHostId = hosts.firstOrNull { it.isActive }?.id
    val onlineHostIds = remember(hosts) { hosts.filter { it.isOnline }.mapTo(HashSet()) { it.id } }
    val machines = orderedLibraryMachines(
        workspace.fleetMachines() + remoteMachines.map { (id, name) -> FleetMachine(id, name, FleetStatus.OFFLINE) },
        activity,
        activeHostId = activeHostId,
    )
    val activeId = remember(hosts, machines, sharedId, revision, selectionVersion, remoteMachines, onlineHostIds, activeHostId) {
        val orderedHostIds = machines.map { it.id }.filter { id -> hosts.any { it.id == id } }
        selection.resolve(
            sharedId = sharedId,
            sharedRevision = revision,
            browsableIds = orderedHostIds,
            remoteIds = remoteMachines.keys,
            onlineIds = onlineHostIds,
            preferredActiveId = activeHostId,
        )
    }
    val host = hosts.firstOrNull { it.id == activeId }
    val remoteName = activeId?.let { remoteMachines[it] }
    val machineProjects = projects.filter { it.environmentId == activeId }
    val filtered = filterLibraryProjects(machineProjects, current.query)
    if (pickerOpen) {
        FleetSwitcherSheet(machines = machines, onClose = { pickerOpen = false }, onSelect = { id ->
            if (id != null) {
                val browsable = hosts.any { it.id == id }
                selection.choose(id, revision, browsable)
                fleet.recordRecent(id)
                if (browsable) preferences.edit().putString("goat.library.machine.v1", id).apply()
                selectionVersion++
            }
        }, onPair = onOpenPairing, selectedId = activeId, pinnedIds = fleetState.pinnedIds,
            recentIds = fleetState.recentIds, allowAllOption = false, preserveOrder = true,
            onTogglePin = fleet::togglePin)
    }
    val keyboard = LocalSoftwareKeyboardController.current
    val keyboardVisible = WindowInsets.ime.getBottom(LocalDensity.current) > 0
    BackHandler(enabled = current.searchOpen) {
        if (keyboardVisible) keyboard?.hide() else search.toggleSearch()
    }
    Column(modifier = modifier.fillMaxSize()) {
        if (current.searchOpen) {
            var focused by remember { mutableStateOf(false) }
            val focus = remember { FocusRequester() }
            LaunchedEffect(Unit) { focus.requestFocusWhenShown() }
            OutlinedTextField(
                value = current.query,
                onValueChange = { search.query = it },
                modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp).focusRequester(focus).onFocusChanged { focused = it.isFocused }.semantics { contentDescription = searchAccessibility },
                placeholder = { Text(libraryText(current.segment.placeholder)) },
                singleLine = true,
                leadingIcon = { Icon(Icons.Rounded.Search, contentDescription = null) },
                trailingIcon = {
                    GoatSearchClearButton(current.query, focused, onClear = { search.query = "" }, clearLabel = libraryText("Clear search"), onExit = search::toggleSearch)
                },
            )
        }
        BoxWithConstraints(modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp)) {
            val titles = LibrarySegment.entries.map { libraryText(it.title) }
            val titleStyle = fittingLabelStyle(titles, MaterialTheme.typography.labelLarge, maxWidth / titles.size - SegmentTitleInset * 2)
            SingleChoiceSegmentedButtonRow(modifier = Modifier.fillMaxWidth()) {
                LibrarySegment.entries.forEachIndexed { index, segment ->
                    SegmentedButton(selected = current.segment == segment, onClick = { search.segment = segment }, shape = SegmentedButtonDefaults.itemShape(index, titles.size), icon = {}) {
                        Text(titles[index], style = titleStyle, maxLines = 1)
                    }
                }
            }
        }
        val label = host?.name ?: remoteName ?: libraryText("No machine")
        val memoryRoot = activeId?.let(memoryRoots::get)
        val path = when (current.segment) {
            // Only the computer knows the folder: it is another one for GOAT Dev and for a moved data folder.
            LibrarySegment.MEMORY -> memoryRoot?.let(::memoryRootLabel) ?: libraryText("Memory")
            LibrarySegment.FILES -> machineProjects.firstOrNull()?.workspaceRoot ?: libraryText("No workspace")
            LibrarySegment.ARTIFACTS -> libraryText("Artifacts")
        }
        val machineAccessibility = libraryFormat("Library machine, {machine}. Double tap to change.", "machine" to label)
        Row(modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp), horizontalArrangement = Arrangement.SpaceBetween) {
            Row(modifier = Modifier.weight(1f), verticalAlignment = androidx.compose.ui.Alignment.CenterVertically) {
                Icon(Icons.Rounded.Folder, contentDescription = null, modifier = Modifier.size(14.dp))
                Spacer(Modifier.width(6.dp))
                Text("$path · $label", maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodySmall)
            }
            if (host == null && remoteName == null && onOpenPairing != null) GoatFilterPill(label = libraryText("Pair machine"), selected = false, onClick = onOpenPairing)
            else if (host == null && remoteName == null) Unit
            else if (hosts.size + remoteMachines.size > 1) GoatLibraryChip(label = label, onClick = { pickerOpen = true }, modifier = Modifier.semantics { contentDescription = machineAccessibility })
            else GoatLibraryChip(label)
        }
        when (current.segment) {
            LibrarySegment.FILES -> LibraryFiles(filtered, machineProjects.size, host?.name, remoteName != null, current.query, workspace.isLoading, onOpenPairing, onOpenProjectFiles,
                coreClient as? GoatBotLibraryClient, host?.id, host?.isOnline == true, activeId?.let { capabilities[it]?.supportsBotLibrary } == true)
            LibrarySegment.MEMORY -> Box(Modifier.weight(1f)) {
                val caps = activeId?.let { capabilities[it] }
                MemoryBrowser(coreClient as? GoatMemoryClient, host?.id, host?.name ?: remoteName, host?.isOnline == true && (library == null || caps?.supportsHostMemory != null), if (library == null) false else caps?.supportsHostMemory, caps?.supportsBotNotes == true, current.query, { search.segment = LibrarySegment.FILES }, onOpenPairing, !current.searchOpen, host?.isOnline == true, memoryRoot, { root -> activeId?.let { memoryRoots[it] = root } })
            }
            LibrarySegment.ARTIFACTS -> LibraryArtifacts(
                coreClient, host, remoteName != null, current.query, artifactRefreshKey,
                onOpenPairing, onOpenArtifact, Modifier.weight(1f),
            )
        }
    }
}

/** Side padding inside a segment, and a little for its border. */
private val SegmentTitleInset = 13.dp

/** RN features/workspace/LibraryTabScreen.tsx:547-627. */
@Composable
private fun LibraryFiles(filtered: List<LibraryProject>, count: Int, machine: String?, remote: Boolean, query: String, loading: Boolean, onPair: (() -> Unit)?, onOpen: ((LibraryProject) -> Unit)?, botClient: GoatBotLibraryClient?, environmentId: String?, connected: Boolean, supportsBotLibrary: Boolean) {
    val tr = appCopy()
    val bottomClearance = si.goat.mobile.navigation.LocalWorkspaceDockClearance.current
    LazyColumn(contentPadding = PaddingValues(start = 16.dp, top = 16.dp, end = 16.dp, bottom = bottomClearance + 16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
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
            GoatLibraryRow(project.projectName, "${project.workspaceRoot} · ${appCopy()("${project.threadCount} ${if (project.threadCount == 1) "thread" else "threads"}")}", modifier = if (onOpen == null) Modifier else Modifier.semantics { contentDescription = tr("Browse ${project.projectName}") }, onClick = onOpen?.let { { it(project) } }) {
                Icon(Icons.Rounded.Folder, contentDescription = null)
            }
        } else item {
            when (libraryFilesEmptyState(machine != null, remote, count, query)) {
                FilesEmptyState.REMOTE -> Text(libraryText("Files are not available for this machine."))
                else -> if (libraryFilesEmptyState(machine != null, remote, count, query) != FilesEmptyState.PAIR || onPair != null) GoatLibraryCard {
                    Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        when (libraryFilesEmptyState(machine != null, remote, count, query)) {
                            FilesEmptyState.NO_MATCH -> { Text(libraryText("No matching folders"), style = MaterialTheme.typography.titleMedium); Text(libraryFormat("No workspace folders match “{query}”.", "query" to query.trim())) }
                            FilesEmptyState.EMPTY -> { Text(libraryText("No workspace folders yet"), style = MaterialTheme.typography.titleMedium); Text(libraryFormat("Projects opened on {machine} will appear here.", "machine" to machine.orEmpty())) }
                            FilesEmptyState.PAIR -> { Text(libraryText("Pair a machine to browse files"), style = MaterialTheme.typography.titleMedium); Text(libraryText("Scan your desktop QR code to inspect workspace folders and files from your phone.")); if (onPair != null) Button(onClick = onPair) { Text(libraryText("Scan QR code")) } }
                            FilesEmptyState.REMOTE -> Unit
                        }
                    }
                }
            }
        }
        if (supportsBotLibrary && environmentId != null && botClient != null) item {
            BotLibrary(botClient, environmentId, connected)
        }
    }
}
