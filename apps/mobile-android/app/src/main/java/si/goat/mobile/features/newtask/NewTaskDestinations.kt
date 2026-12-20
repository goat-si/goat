package si.goat.mobile.features.newtask

import android.app.Application
import android.content.Context
import android.content.ContextWrapper
import androidx.activity.ComponentActivity
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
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
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.HostCallError
import si.goat.mobile.core.HostCallResult
import si.goat.mobile.core.HostMediaPayload
import si.goat.mobile.core.LiveViewHostRpc
import si.goat.mobile.features.filesbrowser.FilesBrowserScreen
import si.goat.mobile.features.richcontent.media.NewTaskAttachmentSource
import si.goat.mobile.features.richcontent.media.PasteInlineResult
import si.goat.mobile.features.richcontent.registerNewTaskAttachmentDestination
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.features.thread.ThreadDraftStore
import si.goat.mobile.ui.theme.GoatTheme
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

    fun controller(coreClient: GoatCoreClient): NewTaskDraftController =
        controllers.getOrPut(coreClient) { NewTaskDraftController(coreClient, store, viewModelScope) }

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
    registerNewTaskAttachmentDestination(
        object : NewTaskAttachmentSource {
            override suspend fun load(attachmentId: String): HostCallResult<HostMediaPayload> {
                val envId = coreClient.workspace.value.hosts.firstOrNull { it.isActive }?.id
                    ?: coreClient.workspace.value.hosts.firstOrNull()?.id
                    ?: return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED))
                return coreClient.loadThreadAttachment(envId, null, attachmentId)
            }

            override fun canPasteInline(attachmentId: String): Boolean = false

            override fun pasteInline(attachmentId: String, text: String): PasteInlineResult =
                PasteInlineResult.Unavailable

            override fun removeFromDraft(attachmentId: String) = Unit
        },
    )
    register(GoatRouteName.NewTaskFiles) {
        val navigator = LocalGoatNavigator.current
        FilesBrowserScreen(
            threadId = null,
            coreClient = coreClient,
            onNavigateBack = { navigator.goBack() },
            projectSubtitle = "Draft files",
            scopeKey = "new-task-files",
        )
    }
    register(GoatRouteName.NewTaskFile) { route ->
        val fileRoute = route as GoatRoute.NewTaskFile
        val navigator = LocalGoatNavigator.current
        FilesBrowserScreen(
            threadId = null,
            coreClient = coreClient,
            onNavigateBack = { navigator.goBack() },
            projectSubtitle = fileRoute.path,
            scopeKey = "new-task-file:${fileRoute.path}",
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
    var name by rememberSaveable { mutableStateOf("") }
    var pathOrUrl by rememberSaveable { mutableStateOf("") }
    var statusMessage by remember { mutableStateOf<String?>(null) }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding()
            .padding(20.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            Text(text = title, style = MaterialTheme.typography.titleLarge, color = colors.foreground)
            TextButton(onClick = { navigator.goBack() }) { Text("Close", color = colors.foregroundMuted) }
        }
        if (mode == AddProjectMode.OVERVIEW) {
            Text("Choose how to add a project on your connected computer.", color = colors.foregroundMuted)
            Button(onClick = { navigator.push(GoatRoute.AddProjectLocal()) }, modifier = Modifier.fillMaxWidth()) {
                Text("Add local folder")
            }
            Button(onClick = { navigator.push(GoatRoute.AddProjectRepository()) }, modifier = Modifier.fillMaxWidth()) {
                Text("Clone Git repository")
            }
            Button(onClick = { navigator.push(GoatRoute.AddProjectNew()) }, modifier = Modifier.fillMaxWidth()) {
                Text("Create new project")
            }
        } else {
            OutlinedTextField(
                value = name,
                onValueChange = { name = it },
                label = { Text(if (mode == AddProjectMode.REPOSITORY) "Project title (optional)" else "Project title") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            OutlinedTextField(
                value = pathOrUrl,
                onValueChange = { pathOrUrl = it },
                label = { Text(if (mode == AddProjectMode.REPOSITORY) "Repository URL" else "Folder path") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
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
                        val method = if (mode == AddProjectMode.REPOSITORY) "clone_project" else "create_project"
                        val trimmedPath = pathOrUrl.trim()
                        val trimmedName = name.trim()
                        val params = if (mode == AddProjectMode.REPOSITORY) {
                            if (trimmedPath.isEmpty()) {
                                statusMessage = "Enter a repository URL first."
                                return@launch
                            }
                            JSONObject().apply {
                                put("remoteUrl", trimmedPath)
                                put("destinationPath", trimmedName.ifBlank { "." })
                                if (trimmedName.isNotEmpty()) put("title", trimmedName)
                            }
                        } else {
                            val resolvedTitle = trimmedName.ifBlank { trimmedPath.substringAfterLast('/') }
                            if (resolvedTitle.isEmpty()) {
                                statusMessage = "Enter a project title or folder path."
                                return@launch
                            }
                            JSONObject().apply {
                                put("title", resolvedTitle)
                                if (trimmedPath.isNotEmpty()) put("workspaceRoot", trimmedPath)
                                put("createWorkspaceRootIfMissing", mode == AddProjectMode.NEW)
                            }
                        }
                        when (val res = rpc.performLiveViewRpc(environmentId, method, params, "crq-${UUID.randomUUID()}")) {
                            is si.goat.mobile.core.CoreValueResult.Success -> navigator.goBack()
                            is si.goat.mobile.core.CoreValueResult.Failure -> statusMessage = res.message
                        }
                    }
                },
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text(if (mode == AddProjectMode.REPOSITORY) "Clone" else "Add project")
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
