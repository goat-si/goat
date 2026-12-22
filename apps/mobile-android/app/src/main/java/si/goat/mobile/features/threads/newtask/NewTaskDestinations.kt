package si.goat.mobile.features.threads.newtask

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
import androidx.compose.ui.unit.dp
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.media.HostCallError
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.devtools.files.FilesBrowserScreen
import si.goat.mobile.features.richcontent.media.AttachmentFileScreen
import si.goat.mobile.features.richcontent.media.NewTaskAttachmentSource
import si.goat.mobile.features.richcontent.media.PasteInlineResult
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

/**
 * Keeps the drafts and their host work across activity recreation (rotation, dark mode) and while a picker
 * covers the draft, like RN's flow provider above the stack: loads, checkouts and sends run in this scope,
 * not in a screen's composition.
 */
class NewTaskFlowHolder(application: Application) : AndroidViewModel(application) {
    /** Drafts are saved in app-private preferences and restored on the next launch (review finding 2). */
    val store = NewTaskFlowStore(
        SharedPreferencesNewTaskDraftPersistence(application.getSharedPreferences(DRAFTS_FILE, Context.MODE_PRIVATE)),
    )
    private val controllers = HashMap<GoatCoreClient, NewTaskDraftController>()

    init {
        NewTaskAttachmentCopies(application, store, viewModelScope).start()
    }

    fun controller(coreClient: GoatCoreClient): NewTaskDraftController =
        controllers.getOrPut(coreClient) {
            NewTaskDraftController(coreClient, store, viewModelScope)
                .also { NewTaskOutbox(coreClient, store, it, viewModelScope).start() }
        }

    private companion object {
        const val DRAFTS_FILE = "goat_new_task_drafts"
    }
}

/** The draft store and the controller that does its host work. */
class NewTaskFlow(val store: NewTaskFlowStore, val controller: NewTaskDraftController)

private tailrec fun Context.componentActivity(): ComponentActivity? = when (this) {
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
            NewTaskFlow(holder.store, holder.controller(coreClient))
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
        val source = remember(coreClient, flow) {
            object : NewTaskAttachmentSource {
                override suspend fun load(attachmentId: String): HostCallResult<HostMediaPayload> {
                    val activeDraft = flow.store.activeRequestId?.let { flow.store.get(it) }
                    val envId = activeDraft?.project?.environmentId
                        ?: coreClient.workspace.value.hosts.firstOrNull { it.isActive }?.id
                        ?: coreClient.workspace.value.hosts.firstOrNull()?.id
                        ?: return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED))
                    return coreClient.loadThreadAttachment(envId, null, attachmentId)
                }

                override fun canPasteInline(attachmentId: String): Boolean =
                    flow.store.activeRequestId != null

                override fun pasteInline(attachmentId: String, text: String): PasteInlineResult {
                    val reqId = flow.store.activeRequestId ?: return PasteInlineResult.Unavailable
                    val trimmed = text.trim()
                    if (trimmed.isEmpty()) return PasteInlineResult.Unavailable
                    val existing = flow.store.get(reqId).text
                    val merged = if (existing.isBlank()) trimmed else "$existing\n\n$trimmed"
                    flow.controller.setText(reqId, merged)
                    flow.controller.removeAttachment(reqId, attachmentId)
                    return PasteInlineResult.Pasted
                }

                override fun removeFromDraft(attachmentId: String) {
                    val reqId = flow.store.activeRequestId ?: return
                    flow.controller.removeAttachment(reqId, attachmentId)
                }
            }
        }
        AttachmentFileScreen(route as GoatRoute.NewTaskAttachment, source)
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
        is CoreValueResult.Success -> {
            val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
            val payload = root.optJSONObject("directoryBrowse")
                ?: root.optJSONObject("value")?.optJSONObject("directoryBrowse")
                ?: root
            val currentDir = payload.optString("parentPath", trimmed).trim().ifEmpty { trimmed }
            val arr = payload.optJSONArray("entries")
            val entries = buildList(arr?.length() ?: 0) {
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
            }
            CoreValueResult.Success(HostDirectoryBrowseResult(currentDir = currentDir, entries = entries))
        }
    }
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
    val navigator = LocalGoatNavigator.current
    val colors = GoatTheme.colors
    val scope = rememberCoroutineScope()
    val envParams = remember(environmentId) {
        if (environmentId.isNullOrBlank()) GoatRouteParams.None
        else GoatRouteParams(mapOf("environmentId" to environmentId))
    }
    var name by rememberSaveable { mutableStateOf("") }
    var pathOrUrl by rememberSaveable { mutableStateOf("") }
    var newFolderName by rememberSaveable { mutableStateOf("") }
    var browsedDir by rememberSaveable { mutableStateOf("") }
    var dirEntries by remember { mutableStateOf<List<HostDirectoryEntry>>(emptyList()) }
    var statusMessage by remember { mutableStateOf<String?>(null) }

    val supportsBrowse = mode == AddProjectMode.LOCAL || mode == AddProjectMode.DESTINATION || mode == AddProjectMode.NEW
    LaunchedEffect(supportsBrowse, environmentId) {
        if (!supportsBrowse) return@LaunchedEffect
        val rpc = coreClient as? LiveViewHostRpc ?: return@LaunchedEffect
        when (val res = browseHostDirectory(rpc, environmentId, pathOrUrl.ifBlank { "~" })) {
            is CoreValueResult.Success -> {
                browsedDir = res.value.currentDir
                if (pathOrUrl.isBlank()) pathOrUrl = res.value.currentDir
                dirEntries = res.value.entries
            }
            is CoreValueResult.Failure -> Unit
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
            Text(text = title, style = MaterialTheme.typography.titleLarge, color = colors.foreground)
            TextButton(onClick = { navigator.goBack() }) { Text("Close", color = colors.foregroundMuted) }
        }
        when (mode) {
            AddProjectMode.OVERVIEW -> {
                Text("Choose how to add a project on your connected computer.", color = colors.foregroundMuted)
                Button(onClick = { navigator.push(GoatRoute.AddProjectLocal(envParams)) }, modifier = Modifier.fillMaxWidth()) {
                    Text("Add local folder")
                }
                Button(onClick = { navigator.push(GoatRoute.AddProjectNew(envParams)) }, modifier = Modifier.fillMaxWidth()) {
                    Text("Create new project")
                }
                OutlinedButton(onClick = { navigator.push(GoatRoute.AddProjectRepository(envParams)) }, modifier = Modifier.fillMaxWidth()) {
                    Text("Clone Git repository (desktop)")
                }
            }
            AddProjectMode.REPOSITORY -> {
                Text(ADD_PROJECT_CLONE_DESKTOP_ONLY_MESSAGE, color = colors.foregroundMuted)
                Button(onClick = { navigator.push(GoatRoute.AddProjectLocal(envParams)) }, modifier = Modifier.fillMaxWidth()) {
                    Text("Add existing folder instead")
                }
            }
            else -> {
                OutlinedTextField(
                    value = name,
                    onValueChange = { name = it },
                    label = { Text("Project title") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                OutlinedTextField(
                    value = pathOrUrl,
                    onValueChange = { pathOrUrl = it },
                    label = { Text("Folder path") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedButton(
                        onClick = {
                            val rpc = coreClient as? LiveViewHostRpc
                            if (rpc == null) {
                                statusMessage = "Connect a live host to browse folders."
                                return@OutlinedButton
                            }
                            scope.launch {
                                when (val res = browseHostDirectory(rpc, environmentId, pathOrUrl.ifBlank { "~" })) {
                                    is CoreValueResult.Success -> {
                                        browsedDir = res.value.currentDir
                                        pathOrUrl = res.value.currentDir
                                        dirEntries = res.value.entries
                                        statusMessage = null
                                    }
                                    is CoreValueResult.Failure -> statusMessage = res.message
                                }
                            }
                        },
                        modifier = Modifier.weight(1f),
                    ) {
                        Text("Browse folder")
                    }
                }
                if (dirEntries.isNotEmpty()) {
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text(
                            text = if (browsedDir.isNotBlank()) "Folders in $browsedDir" else "Folders",
                            style = MaterialTheme.typography.labelMedium,
                            color = colors.foregroundMuted,
                        )
                        dirEntries.take(8).forEach { entry ->
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .heightIn(min = 44.dp)
                                    .clickable {
                                        pathOrUrl = entry.fullPath
                                        if (name.isBlank()) name = entry.name
                                        val rpc = coreClient as? LiveViewHostRpc ?: return@clickable
                                        val drillPath = if (entry.fullPath == "/") "/" else "${entry.fullPath.trimEnd('/')}/"
                                        scope.launch {
                                            val res = browseHostDirectory(rpc, environmentId, drillPath)
                                            if (res is CoreValueResult.Success) {
                                                browsedDir = res.value.currentDir
                                                dirEntries = res.value.entries
                                            }
                                        }
                                    }
                                    .padding(vertical = 8.dp),
                            ) {
                                Text(entry.name, color = colors.foreground, style = MaterialTheme.typography.bodyMedium)
                            }
                        }
                    }
                }
                Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedTextField(
                        value = newFolderName,
                        onValueChange = { newFolderName = it },
                        label = { Text("New folder name") },
                        singleLine = true,
                        modifier = Modifier.weight(1f),
                    )
                    OutlinedButton(
                        enabled = newFolderName.isNotBlank() && pathOrUrl.isNotBlank(),
                        onClick = {
                            val rpc = coreClient as? LiveViewHostRpc
                            if (rpc == null) {
                                statusMessage = "Connect a live host to create folders."
                                return@OutlinedButton
                            }
                            scope.launch {
                                when (val res = createHostDirectory(rpc, environmentId, pathOrUrl, newFolderName)) {
                                    is CoreValueResult.Success -> {
                                        pathOrUrl = res.value.fullPath
                                        if (name.isBlank()) name = res.value.name
                                        newFolderName = ""
                                        statusMessage = "Created ${res.value.name}"
                                    }
                                    is CoreValueResult.Failure -> statusMessage = res.message
                                }
                            }
                        },
                    ) {
                        Text("Create")
                    }
                }
                statusMessage?.let { Text(it, color = colors.foregroundMuted) }
                Button(
                    enabled = pathOrUrl.isNotBlank() || name.isNotBlank(),
                    onClick = {
                        val rpc = coreClient as? LiveViewHostRpc
                        if (rpc == null) {
                            statusMessage = "Connect a live host to add projects."
                            return@Button
                        }
                        scope.launch {
                            val trimmedPath = pathOrUrl.trim()
                            val trimmedName = name.trim()
                            val resolvedTitle = trimmedName.ifBlank { trimmedPath.substringAfterLast('/') }
                            if (resolvedTitle.isEmpty()) {
                                statusMessage = "Enter a project title or folder path."
                                return@launch
                            }
                            val params = JSONObject().apply {
                                put("title", resolvedTitle)
                                if (trimmedPath.isNotEmpty()) put("workspaceRoot", trimmedPath)
                                put("createWorkspaceRootIfMissing", mode == AddProjectMode.NEW)
                            }
                            when (val res = rpc.performLiveViewRpc(environmentId, "create_project", params, "crq-${UUID.randomUUID()}")) {
                                is CoreValueResult.Success -> navigator.goBack()
                                is CoreValueResult.Failure -> statusMessage = res.message
                            }
                        }
                    },
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text("Add project")
                }
            }
        }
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
