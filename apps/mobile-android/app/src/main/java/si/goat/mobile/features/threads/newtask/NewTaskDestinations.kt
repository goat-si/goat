package si.goat.mobile.features.threads.newtask

import androidx.compose.runtime.snapshotFlow
import kotlinx.coroutines.flow.first
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.ui.Alignment
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.Job
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.ProjectMetadataUpdate
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.navigation.GoatThreadTarget
import android.app.Application
import android.content.Context
import android.content.ContextWrapper
import androidx.activity.ComponentActivity
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import androidx.compose.ui.unit.dp
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.devtools.files.FilesBrowserScreen
import si.goat.mobile.features.richcontent.media.AttachmentFileScreen
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.designsystem.theme.GoatTheme
import java.util.UUID
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * Keeps the drafts and their host work across activity recreation (rotation, dark mode) and while a picker
 * covers the draft, like RN's flow provider above the stack: loads, checkouts and sends run in this scope,
 * not in a screen's composition.
 */
class NewTaskFlowHolder(application: Application) : AndroidViewModel(application) {
    private val runtime = NewTaskRuntime.of(application)
    private val onStack = HashSet<String>()

    val store: NewTaskFlowStore get() = runtime.store

    fun controller(coreClient: GoatCoreClient): NewTaskDraftController = runtime.controller(coreClient)

    /** Keeps a draft open while its route is anywhere on this activity's stack, also under a picker or a file. */
    fun holdWhile(requestId: String, isOnStack: () -> Boolean) {
        if (!onStack.add(requestId)) return
        store.hold(requestId)
        viewModelScope.launch {
            snapshotFlow(isOnStack).first { !it }
        }.invokeOnCompletion {
            onStack.remove(requestId)
            store.release(requestId)
        }
    }
}

/** The draft store and the controller that does its host work. */
class NewTaskFlow(
    val store: NewTaskFlowStore,
    val controller: NewTaskDraftController,
    val holdWhile: (requestId: String, isOnStack: () -> Boolean) -> Unit = { _, _ -> },
)

internal tailrec fun Context.componentActivity(): ComponentActivity? = when (this) {
    is ComponentActivity -> this
    is ContextWrapper -> baseContext.componentActivity()
    else -> null
}

/** The activity's draft flow; a context without an activity (previews) gets one of its own for the composition. */
@Composable
fun rememberNewTaskFlow(coreClient: GoatCoreClient): NewTaskFlow {
    val activity = LocalContext.current.componentActivity()
    val scope = androidx.compose.runtime.rememberCoroutineScope()
    return remember(activity, coreClient) {
        val holder = activity?.let { ViewModelProvider(it)[NewTaskFlowHolder::class.java] }
        if (holder != null) {
            NewTaskFlow(holder.store, holder.controller(coreClient), holder::holdWhile)
        } else {
            val store = NewTaskFlowStore()
            NewTaskFlow(store, NewTaskDraftController(coreClient, store, scope))
        }
    }
}

/**
 * The new-task routes lane A9 owns: NewTaskProject, NewTaskEnvironment, NewTaskBranch (Stack.tsx:825-839) and the
 * draft's NewTaskThreadSettings and NewTaskModelPicker (Stack.tsx:884-892).
 * The draft itself is the Thread route with draft params; [NewTaskDraftDestination] draws it.
 */
fun GoatDestinationRegistry.registerNewTaskDestinations(coreClient: GoatCoreClient, threadDrafts: ThreadDraftStore) {
    register(GoatRouteName.NewTaskProject) { route ->
        NewTaskProjectScreen(route as GoatRoute.NewTaskProject, coreClient, rememberNewTaskFlow(coreClient).store, threadDrafts)
    }
    register(GoatRouteName.NewTaskEnvironment) { NewTaskEnvironmentScreen(coreClient, rememberNewTaskFlow(coreClient)) }
    register(GoatRouteName.NewTaskBranch) { NewTaskBranchScreen(coreClient, rememberNewTaskFlow(coreClient)) }
    register(GoatRouteName.NewTaskThreadSettings) { NewTaskThreadSettingsScreen(rememberNewTaskFlow(coreClient)) }
    register(GoatRouteName.NewTaskModelPicker) { NewTaskModelPickerScreen(rememberNewTaskFlow(coreClient)) }
    register(GoatRouteName.NewTaskAttachment) { route ->
        val flow = rememberNewTaskFlow(coreClient)
        val attachment = route as GoatRoute.NewTaskAttachment
        val context = LocalContext.current
        val navigator = LocalGoatNavigator.current
        val source = remember(coreClient, flow, attachment.attachmentId) {
            val requestId = newTaskAttachmentRequestId(navigator.stack, flow.store, attachment.attachmentId)
            NewTaskDraftAttachmentSource(context, coreClient, flow.store, flow.controller, requestId)
        }
        AttachmentFileScreen(attachment, source)
    }
    register(GoatRouteName.NewTaskFiles) {
        val navigator = LocalGoatNavigator.current
        val flow = rememberNewTaskFlow(coreClient)
        val activeDraft = flow.store.activeRequestId?.let { flow.store.get(it) }
        val projectRef = activeDraft?.project
        val envId = projectRef?.environmentId
        val projectTitle = coreClient.newTaskCatalog.value.projects
            .firstOrNull { it.ref == projectRef }?.title
            ?: "Draft files"
        FilesBrowserScreen(
            threadId = envId?.let { "$it::draft" },
            coreClient = coreClient,
            onNavigateBack = { navigator.goBack() },
            projectSubtitle = projectTitle,
            scopeKey = "new-task-files:${envId.orEmpty()}:${projectRef?.projectId.orEmpty()}",
        )
    }
    register(GoatRouteName.NewTaskFile) { route ->
        val fileRoute = route as GoatRoute.NewTaskFile
        val navigator = LocalGoatNavigator.current
        val flow = rememberNewTaskFlow(coreClient)
        val envId = flow.store.activeRequestId?.let { flow.store.get(it) }?.project?.environmentId
        FilesBrowserScreen(
            threadId = envId?.let { "$it::draft" },
            coreClient = coreClient,
            onNavigateBack = { navigator.goBack() },
            projectSubtitle = fileRoute.path,
            scopeKey = "new-task-file:${envId.orEmpty()}:${fileRoute.path}",
        )
    }
    register(GoatRouteName.AddProject) { route ->
        AddProjectFlowScreen(
            title = "Add project",
            environmentId = (route as GoatRoute.AddProject).params["environmentId"],
            mode = AddProjectMode.OVERVIEW,
            coreClient = coreClient,
        )
    }
    register(GoatRouteName.AddProjectRepository) { route ->
        AddProjectFlowScreen(
            title = "Clone repository",
            environmentId = (route as GoatRoute.AddProjectRepository).params["environmentId"],
            mode = AddProjectMode.REPOSITORY,
            coreClient = coreClient,
        )
    }
    register(GoatRouteName.AddProjectDestination) { route ->
        AddProjectFlowScreen(
            title = "Destination folder",
            environmentId = (route as GoatRoute.AddProjectDestination).params["environmentId"],
            mode = AddProjectMode.DESTINATION,
            coreClient = coreClient,
        )
    }
    register(GoatRouteName.AddProjectLocal) { route ->
        AddProjectFlowScreen(
            title = "Add existing folder",
            environmentId = (route as GoatRoute.AddProjectLocal).params["environmentId"],
            mode = AddProjectMode.LOCAL,
            coreClient = coreClient,
        )
    }
    register(GoatRouteName.AddProjectNew) { route ->
        AddProjectFlowScreen(
            title = "New project",
            environmentId = (route as GoatRoute.AddProjectNew).params["environmentId"],
            mode = AddProjectMode.NEW,
            coreClient = coreClient,
        )
    }
}

private enum class AddProjectMode { OVERVIEW, REPOSITORY, DESTINATION, LOCAL, NEW }

internal data class HostDirectoryEntry(
    val name: String,
    val fullPath: String,
)

internal data class HostDirectoryBrowseResult(
    val currentDir: String,
    val entries: List<HostDirectoryEntry>,
    /** The host left folders out, so this list does not hold them all. */
    val truncated: Boolean = false,
)

internal data class HostDirectoryCreatedResult(
    val name: String,
    val fullPath: String,
)

/**
 * Queries the paired host's `browse_directory` closed frame (`client_frame_workspace_turns.rs:102`).
 * Phones never send `machine` on `browse_directory`.
 */
internal suspend fun browseHostDirectory(
    rpc: LiveViewHostRpc,
    environmentId: String?,
    partialPath: String,
    cwd: String? = null,
): CoreValueResult<HostDirectoryBrowseResult> {
    val trimmed = partialPath.trim().ifEmpty { "~" }
    val params = JSONObject().apply {
        put("partialPath", trimmed)
        cwd?.trim()?.takeIf { it.isNotEmpty() }?.let { put("cwd", it) }
    }
    return when (val res = rpc.performLiveViewRpc(environmentId, "browse_directory", params, "crq-${UUID.randomUUID()}")) {
        is CoreValueResult.Failure -> res
        is CoreValueResult.Success -> CoreValueResult.Success(parseDirectoryBrowse(res.value, trimmed))
    }
}

/** Reads a `directoryBrowse` answer. The folder is [asked] when the answer names none. */
internal fun parseDirectoryBrowse(raw: String, asked: String): HostDirectoryBrowseResult {
    val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
    val payload = root.optJSONObject("directoryBrowse")
        ?: root.optJSONObject("value")?.optJSONObject("directoryBrowse")
        ?: root
    val currentDir = payload.optString("parentPath", asked).trim().ifEmpty { asked }
    val arr = payload.optJSONArray("entries")
    val entries = buildList<HostDirectoryEntry>(arr?.length() ?: 0) {
        if (arr != null) {
            for (i in 0 until arr.length()) {
                val entry = arr.optJSONObject(i)
                if (entry != null) {
                    val name = entry.optString("name", "").trim()
                    val fullPath = entry.optString("fullPath", entry.optString("path", "")).trim()
                        .ifEmpty { if (name.isNotEmpty()) "${currentDir.trimEnd('/')}/$name" else "" }
                    if (fullPath.isNotEmpty()) {
                        add(HostDirectoryEntry(name = name.ifEmpty { fullPath.substringAfterLast('/') }, fullPath = fullPath))
                    }
                } else {
                    val str = arr.optString(i, "").trim()
                    if (str.isNotEmpty()) {
                        add(HostDirectoryEntry(name = str.substringAfterLast('/').ifEmpty { str }, fullPath = str))
                    }
                }
            }
        }
    }.distinctBy { it.fullPath }
    return HostDirectoryBrowseResult(currentDir = currentDir, entries = entries, truncated = payload.optBoolean("truncated", false))
}

/**
 * Dispatches `create_directory` closed frame (`client_frame_workspace_turns.rs:280`) on the paired host.
 * Phones never send `machine` on `create_directory`.
 */
internal suspend fun createHostDirectory(
    rpc: LiveViewHostRpc,
    environmentId: String?,
    parentPath: String,
    name: String,
): CoreValueResult<HostDirectoryCreatedResult> {
    val cleanParent = parentPath.trim()
    val cleanName = name.trim()
    if (cleanParent.isEmpty()) return CoreValueResult.Failure("Choose a parent folder first.")
    if (cleanName.isEmpty() || cleanName == "." || cleanName == ".." || cleanName.contains('/') || cleanName.contains('\\')) {
        return CoreValueResult.Failure("Enter a valid folder name.")
    }
    val params = JSONObject()
        .put("parentPath", cleanParent)
        .put("name", cleanName)
    return when (val res = rpc.performLiveViewRpc(environmentId, "create_directory", params, "crq-${UUID.randomUUID()}")) {
        is CoreValueResult.Failure -> res
        is CoreValueResult.Success -> {
            val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
            val created = root.optJSONObject("directoryCreated") ?: root
            val resolvedName = created.optString("name", cleanName).trim().ifEmpty { cleanName }
            val fullPath = created.optString("fullPath", "${cleanParent.trimEnd('/')}/$resolvedName").trim()
                .ifEmpty { "${cleanParent.trimEnd('/')}/$resolvedName" }
            CoreValueResult.Success(HostDirectoryCreatedResult(name = resolvedName, fullPath = fullPath))
        }
    }
}

/**
 * `clone_project` is `PhoneFramePolicy::LocalUiOnly` on paired phone sockets (`phone_policy.rs:733`).
 * Gate it cleanly on mobile instead of sending a guaranteed-rejected frame.
 */
internal const val ADD_PROJECT_CLONE_DESKTOP_ONLY_MESSAGE: String =
    "Cloning Git repositories is available from GOAT on your computer. Add an existing folder or create a new folder from your phone."

@Composable
private fun AddProjectFlowScreen(
    title: String,
    environmentId: String?,
    mode: AddProjectMode,
    coreClient: GoatCoreClient,
) {
    val tr = appCopy()
    val navigator = LocalGoatNavigator.current
    val colors = GoatTheme.colors
    val scope = rememberCoroutineScope()
    val flow = rememberNewTaskFlow(coreClient)
    val catalog by coreClient.newTaskCatalog.collectAsStateWithLifecycle()
    val machines = addProjectMachines(catalog)
    var pickedMachine by rememberSaveable { mutableStateOf(environmentId) }
    val machineId = pickedMachine?.takeIf { it.isNotBlank() } ?: machines.firstOrNull()?.environmentId
    val envParams = remember(machineId) {
        if (machineId.isNullOrBlank()) GoatRouteParams.None
        else GoatRouteParams(mapOf("environmentId" to machineId))
    }
    var name by rememberSaveable { mutableStateOf("") }
    var pathOrUrl by rememberSaveable { mutableStateOf("") }
    var newFolderName by rememberSaveable { mutableStateOf("") }
    var browsedDir by rememberSaveable { mutableStateOf("") }
    var dirEntries by remember { mutableStateOf<List<HostDirectoryEntry>>(emptyList()) }
    var statusMessage by remember { mutableStateOf<String?>(null) }
    var alert by remember { mutableStateOf<NewTaskAlert?>(null) }
    var browseJob by remember { mutableStateOf<Job?>(null) }
    val publisher = rememberNewProjectPublisher()
    val publishState by publisher.state.collectAsStateWithLifecycle()
    var adding by remember { mutableStateOf(false) }
    val creating = publishState.isRunning
    var publishWanted by rememberSaveable { mutableStateOf(false) }
    val publishAccount = rememberPublishAccount(coreClient as? LiveViewHostRpc, machineId, wanted = mode == AddProjectMode.NEW, publishing = publishWanted)
    // Also while the account is not known: the project must not be made without the repository that was asked for.
    val publishes = mode == AddProjectMode.NEW && publishWanted

    val supportsBrowse = mode == AddProjectMode.LOCAL || mode == AddProjectMode.DESTINATION || mode == AddProjectMode.NEW
    // Only the newest folder answer counts, also after the machine changed.
    fun openFolder(path: String) {
        val rpc = coreClient as? LiveViewHostRpc
        if (rpc == null) {
            statusMessage = tr("Connect a live host to browse folders.")
            return
        }
        browseJob?.cancel()
        val typed = pathOrUrl
        browseJob = scope.launch {
            when (val res = browseHostDirectory(rpc, machineId, browsePath(path))) {
                is CoreValueResult.Success -> {
                    browsedDir = res.value.currentDir
                    // The person may have typed on while the machine answered.
                    if (pathOrUrl == typed) pathOrUrl = res.value.currentDir
                    dirEntries = res.value.entries
                    statusMessage = null
                }
                is CoreValueResult.Failure -> statusMessage = res.message
            }
        }
    }
    LaunchedEffect(supportsBrowse, machineId) {
        if (supportsBrowse && machineId != null && coreClient is LiveViewHostRpc) openFolder(pathOrUrl)
    }

    fun openProject(target: NewTaskProject) {
        val waiting = navigator.stack.asReversed().firstNotNullOfOrNull { ((it.route as? GoatRoute.Thread)?.target as? GoatThreadTarget.Draft)?.draft }
        waiting?.let {
            flow.store.resetWorkspace(it.requestId)
            // Back to the draft that waits for a project, so it is replaced and not opened twice.
            while ((navigator.topRoute as? GoatRoute.Thread)?.target != GoatThreadTarget.Draft(it)) navigator.goBack()
        }
        val draft = (waiting ?: GoatThreadDraft()).copy(environmentId = target.environmentId, projectId = target.id)
        navigator.navigate(GoatRoute.Thread(GoatThreadTarget.Draft(draft)))
    }

    // The button is a verb. The catalog's "Open" is the state of a pull request.
    val openLabel = stringResource(R.string.action_open)

    /** RN useOpenExistingProject: a folder that is already a project is opened, and brought back when archived. */
    suspend fun showExisting(existing: NewTaskProject) {
        val available = !existing.isArchived ||
            coreClient.updateManagedProject(existing.environmentId, existing.id, ProjectMetadataUpdate(archived = false)) == CoreActionResult.Accepted
        alert = if (available) {
            NewTaskAlert(
                tr("Project already exists"),
                existing.title,
                listOf(NewTaskAlertButton(tr("Cancel")), NewTaskAlertButton(openLabel) { openProject(existing) }),
                messageIsName = true,
            )
        } else {
            NewTaskAlert(tr("Project already exists"), tr.message("${existing.title} is still archived. Try again later."))
        }
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding()
            .verticalScroll(rememberScrollState())
            .padding(20.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            Text(text = tr.phrase(title), style = MaterialTheme.typography.titleLarge, color = colors.foreground)
            TextButton(enabled = !creating, onClick = { navigator.goBack() }) { Text(tr("Close"), color = colors.foregroundMuted) }
        }
        if (machines.size > 1 && mode != AddProjectMode.REPOSITORY) {
            NewTaskGroupedCard {
                machines.forEachIndexed { index, machine ->
                    if (index > 0) NewTaskRowDivider()
                    NewTaskSelectionRow(
                        title = machine.label,
                        subtitle = machine.statusText,
                        selected = machine.environmentId == machineId,
                        enabled = !creating,
                        onClick = {
                            if (machine.environmentId != machineId) {
                                browseJob?.cancel()
                                pickedMachine = machine.environmentId
                                // A folder belongs to one machine.
                                pathOrUrl = ""
                                browsedDir = ""
                                dirEntries = emptyList()
                                statusMessage = null
                            }
                        },
                    )
                }
            }
        }
        when (mode) {
            AddProjectMode.OVERVIEW -> {
                Text(tr("Choose how to add a project on your connected computer."), color = colors.foregroundMuted)
                Button(onClick = { navigator.push(GoatRoute.AddProjectLocal(envParams)) }, modifier = Modifier.fillMaxWidth()) {
                    Text(tr("Add local folder"))
                }
                Button(onClick = { navigator.push(GoatRoute.AddProjectNew(envParams)) }, modifier = Modifier.fillMaxWidth()) {
                    Text(tr("Create new project"))
                }
                OutlinedButton(onClick = { navigator.push(GoatRoute.AddProjectRepository(envParams)) }, modifier = Modifier.fillMaxWidth()) {
                    Text(tr("Clone Git repository (desktop)"))
                }
            }
            AddProjectMode.REPOSITORY -> {
                Text(tr(ADD_PROJECT_CLONE_DESKTOP_ONLY_MESSAGE), color = colors.foregroundMuted)
                Button(onClick = { navigator.push(GoatRoute.AddProjectLocal(envParams)) }, modifier = Modifier.fillMaxWidth()) {
                    Text(tr("Add existing folder instead"))
                }
            }
            else -> {
                OutlinedTextField(
                    value = name,
                    onValueChange = { name = it },
                    label = { Text(tr("Project title")) },
                    singleLine = true,
                    enabled = !creating,
                    modifier = Modifier.fillMaxWidth(),
                )
                if (mode == AddProjectMode.NEW && (publishAccount.name != null || publishWanted)) {
                    PublishToGitHubCard(publishAccount, publishWanted, enabled = !creating && !adding) { publisher.consume(); publishWanted = it }
                }
                if (mode == AddProjectMode.NEW) NewProjectProgress(publisher) { navigator.goBack() }
                if (!publishes) {
                    OutlinedTextField(
                        value = pathOrUrl,
                        onValueChange = { pathOrUrl = it },
                        label = { Text(tr("Folder path")) },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        OutlinedButton(
                            onClick = { openFolder(pathOrUrl) },
                            modifier = Modifier.weight(1f),
                        ) {
                            Text(tr("Browse folder"))
                        }
                    }
                    val parent = parentDirectory(browsedDir)
                    if (dirEntries.isNotEmpty() || parent != null) {
                        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text(
                                text = if (browsedDir.isNotBlank()) tr("Folders in $browsedDir") else tr("Folders"),
                                style = MaterialTheme.typography.labelMedium,
                                color = colors.foregroundMuted,
                            )
                            LazyColumn(modifier = Modifier.fillMaxWidth().heightIn(max = 320.dp).testTag("add-project-folders")) {
                                if (parent != null) {
                                    item(key = "parent") { FolderRow("Parent folder") { openFolder(parent) } }
                                }
                                items(dirEntries, key = { "folder:" + it.fullPath }) { entry ->
                                    FolderRow(entry.name) {
                                        if (name.isBlank()) name = entry.name
                                        openFolder(entry.fullPath)
                                    }
                                }
                            }
                        }
                    }
                    Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        OutlinedTextField(
                            value = newFolderName,
                            onValueChange = { newFolderName = it },
                            label = { Text(tr("New folder name")) },
                            singleLine = true,
                            modifier = Modifier.weight(1f),
                        )
                        OutlinedButton(
                            enabled = newFolderName.isNotBlank() && pathOrUrl.isNotBlank(),
                            onClick = {
                                val rpc = coreClient as? LiveViewHostRpc
                                if (rpc == null) {
                                    statusMessage = tr("Connect a live host to create folders.")
                                    return@OutlinedButton
                                }
                                scope.launch {
                                    when (val res = createHostDirectory(rpc, machineId, pathOrUrl, newFolderName)) {
                                        is CoreValueResult.Success -> {
                                            pathOrUrl = res.value.fullPath
                                            if (name.isBlank()) name = res.value.name
                                            newFolderName = ""
                                            statusMessage = tr("Created ${res.value.name}")
                                        }
                                        is CoreValueResult.Failure -> statusMessage = res.message
                                    }
                                }
                            },
                        ) {
                            Text(tr("Create"))
                        }
                    }
                }
                statusMessage?.let { Text(tr.message(it), color = colors.foregroundMuted) }
                Button(
                    // Only a new project can do without a folder: the computer makes one from the title.
                    enabled = when {
                        publishes -> name.isNotBlank() && publishAccount.name != null && !creating && !adding
                        mode == AddProjectMode.NEW -> !adding && (pathOrUrl.isNotBlank() || name.isNotBlank())
                        else -> !adding && pathOrUrl.isNotBlank()
                    },
                    onClick = {
                        val rpc = coreClient as? LiveViewHostRpc
                        if (rpc == null) {
                            statusMessage = tr("Connect a live host to add projects.")
                            return@Button
                        }
                        if (adding) return@Button
                        if (publishes) {
                            publisher.create(rpc, machineId, name.trim(), publishAccount.name ?: return@Button)
                            return@Button
                        }
                        adding = true
                        scope.launch {
                            val trimmedPath = pathOrUrl.trim()
                            val trimmedName = name.trim()
                            val resolvedTitle = trimmedName.ifBlank { workspaceFolderName(trimmedPath).orEmpty() }
                            if (resolvedTitle.isEmpty()) {
                                statusMessage = tr("Enter a project title or folder path.")
                                adding = false
                                return@launch
                            }
                            existingProjectAt(coreClient.newTaskCatalog.value, machineId, trimmedPath)?.let {
                                showExisting(it)
                                adding = false
                                return@launch
                            }
                            val params = newProjectParams(resolvedTitle, trimmedPath, createFolder = mode == AddProjectMode.NEW)
                            when (val res = rpc.performLiveViewRpc(machineId, "create_project", params, "crq-${UUID.randomUUID()}")) {
                                // The page is closing, so the button stays off.
                                is CoreValueResult.Success -> navigator.goBack()
                                is CoreValueResult.Failure -> {
                                    statusMessage = res.message
                                    adding = false
                                }
                            }
                        }
                    },
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(tr("Add project"))
                }
            }
        }
    }
    alert?.let { NewTaskAlertDialog(it) { alert = null } }
}

@Composable
private fun FolderRow(label: String, onClick: () -> Unit) {
    Row(
        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(role = Role.Button, onClick = onClick).padding(vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, color = GoatTheme.colors.foreground, style = MaterialTheme.typography.bodyMedium)
    }
}

/** Machines this phone can add a project on: a relayed fleet machine takes no folder requests from a phone. */
internal fun addProjectMachines(catalog: NewTaskCatalog): List<NewTaskEnvironment> =
    catalog.environments.filter { it.fleet == null && it.phase == NewTaskConnectionPhase.CONNECTED && it.canOperate }

private val DRIVE_ROOT = Regex("^[a-zA-Z]:$")

/** A folder path that lists the folder itself; without the last separator the host lists its siblings. */
internal fun browsePath(path: String): String {
    val clean = path.trim()
    return when {
        clean.isEmpty() || clean == "~" -> "~"
        clean.endsWith('/') || clean.endsWith('\\') -> clean
        else -> clean + if ('\\' in clean) '\\' else '/'
    }
}

/** The folder above [path], or null at a file system root. */
internal fun parentDirectory(path: String): String? {
    val clean = path.trim().trimEnd('/', '\\')
    if (clean.isEmpty() || DRIVE_ROOT.matches(clean)) return null
    val cut = clean.lastIndexOfAny(charArrayOf('/', '\\'))
    if (cut < 0) return null
    val parent = clean.substring(0, cut)
    return if (parent.isEmpty() || DRIVE_ROOT.matches(parent)) parent + clean[cut] else parent
}

/** The project that already uses the folder [path] on this machine, archived ones included. */
internal fun existingProjectAt(catalog: NewTaskCatalog, environmentId: String?, path: String): NewTaskProject? {
    val folder = path.trim().trimEnd('/', '\\')
    if (folder.isEmpty()) return null
    return catalog.projects.firstOrNull {
        it.environmentId == environmentId && !it.isScratch && it.workspaceRoot.trim().trimEnd('/', '\\') == folder
    }
}

/**
 * RN `Thread` with `{ draft }` params (AdaptiveWorkspaceLayout.tsx:547-566). A split window's detail pane passes
 * [onThreadStarted] to show the started thread in the pane; by default it opens as the workspace detail.
 */
@Composable
fun NewTaskDraftDestination(draft: GoatThreadDraft, coreClient: GoatCoreClient, onThreadStarted: ((GoatThreadRef) -> Unit)? = null) {
    NewTaskDraftScreen(draft, coreClient, rememberNewTaskFlow(coreClient), onThreadStarted)
}
