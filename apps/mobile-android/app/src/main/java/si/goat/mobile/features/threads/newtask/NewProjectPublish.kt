package si.goat.mobile.features.threads.newtask

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import androidx.lifecycle.viewModelScope
import java.util.UUID
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc

/** Where creating a project together with its GitHub repository stands. */
sealed interface NewProjectState {
    data object Idle : NewProjectState
    data object Creating : NewProjectState
    data class Publishing(val repository: String) : NewProjectState

    /** Both are there. [commitError] is why the computer could not make the first commit, when it could not. */
    data class Done(val commitError: String?) : NewProjectState

    /** Nothing was published. [unanswered] when the computer did not say whether it made the project. */
    data class NotCreated(val message: String, val unanswered: Boolean) : NewProjectState

    /** The project is there. [unanswered] when the computer did not say whether it published it. [commitError] as in [Done]. */
    data class NotPublished(val message: String, val unanswered: Boolean, val commitError: String? = null) : NewProjectState

    val isRunning: Boolean get() = this is Creating || this is Publishing
}

/**
 * Creates a project from its title and then a private GitHub repository for it (RN AddProjectNewScreen,
 * AddProjectScreen.tsx:752-830). Only a title makes the host prepare a folder with Git and a first commit, which is what can
 * be published. Runs outside the screen, so turning the phone between the two steps does not lose the second.
 */
class NewProjectPublisher(private val scope: CoroutineScope) {
    private val current = MutableStateFlow<NewProjectState>(NewProjectState.Idle)
    val state: StateFlow<NewProjectState> = current.asStateFlow()

    /** The request the computer did not answer: the same title again repeats it, so it makes no second project. */
    private var unanswered: Pair<String, String>? = null

    fun consume() {
        if (!current.value.isRunning) current.value = NewProjectState.Idle
    }

    internal fun create(rpc: LiveViewHostRpc, environmentId: String?, title: String, account: String) {
        if (current.value.isRunning) return
        current.value = NewProjectState.Creating
        scope.launch { current.value = run(rpc, environmentId, title, account) }
    }

    private suspend fun run(rpc: LiveViewHostRpc, environmentId: String?, title: String, account: String): NewProjectState {
        val wanted = "${environmentId.orEmpty()}|$title"
        val key = unanswered?.takeIf { it.first == wanted }?.second ?: freshCid()
        val created = when (val res = rpc.performLiveViewRpc(environmentId, "create_project", newProjectParams(title, "", createFolder = true), key)) {
            is CoreValueResult.Failure -> {
                unanswered = (wanted to key).takeIf { res.isUnanswered }
                return NewProjectState.NotCreated(res.message, res.isUnanswered)
            }
            is CoreValueResult.Success -> JSONObject(res.value).let { it.optJSONObject("projectCreated") ?: it }
        }
        unanswered = null
        val commitError = created.text("commitError").ifEmpty { null }
        val folder = created.text("workspaceRoot")
        val name = workspaceFolderName(folder)
        if (name.isNullOrEmpty()) return NewProjectState.NotPublished("The computer did not say where the project is.", unanswered = false, commitError)
        val repository = "$account/$name"
        current.value = NewProjectState.Publishing(repository)
        // The host refuses a Git write that names neither a thread nor this intent (execute_10_16.rs:362).
        val params = JSONObject().put("cwd", folder).put("provider", GITHUB).put("repository", repository).put("expectedAccount", account)
            .put("visibility", "private").put("remoteName", "origin").put("protocol", "auto").put("cwdOnlyIntent", "project")
        return when (val res = rpc.performLiveViewRpc(environmentId, "publish_repository", params, freshCid())) {
            is CoreValueResult.Failure -> NewProjectState.NotPublished(res.message, res.isUnanswered, commitError)
            is CoreValueResult.Success -> NewProjectState.Done(commitError)
        }
    }

    private fun freshCid() = "crq-${UUID.randomUUID()}"

    private val CoreValueResult.Failure.isUnanswered: Boolean get() = isUnavailable || errorCode == "unknown_outcome"
}

private const val GITHUB = "github"

private fun JSONObject.text(key: String): String = if (isNull(key)) "" else optString(key).trim()

/** `create_project`. A project started from its title takes only a title (goat2-host-projects frames.rs:199). */
internal fun newProjectParams(title: String, folder: String, createFolder: Boolean): JSONObject = JSONObject().put("title", title).apply {
    if (folder.isNotEmpty()) put("workspaceRoot", folder).put("createWorkspaceRootIfMissing", createFolder)
}

/** The GitHub account the computer would publish with, or null when it cannot (web PublishRepositoryDialog.tsx:63-64). */
internal suspend fun loadPublishAccount(rpc: LiveViewHostRpc, environmentId: String?): String? {
    val answer = rpc.performLiveViewRpc(environmentId, "forge_providers", JSONObject(), "crq-${UUID.randomUUID()}") as? CoreValueResult.Success ?: return null
    val providers = runCatching { JSONObject(answer.value).optJSONArray("forgeProviders") }.getOrNull() ?: return null
    val github = (0 until providers.length()).mapNotNull(providers::optJSONObject).firstOrNull { it.text("kind") == GITHUB } ?: return null
    val auth = github.optJSONObject("publishAuth") ?: return null
    return auth.text("account").takeIf { it.isNotEmpty() && github.text("status") == "available" && auth.text("status") == "authenticated" }
}

class NewProjectHolder : ViewModel() {
    val publisher = NewProjectPublisher(viewModelScope)
}

@Composable
internal fun rememberNewProjectPublisher(): NewProjectPublisher {
    val activity = LocalContext.current.componentActivity()
    val scope = rememberCoroutineScope()
    return remember(activity) { activity?.let { ViewModelProvider(it)[NewProjectHolder::class.java].publisher } ?: NewProjectPublisher(scope) }
}

/** The GitHub account of one computer. [name] is null when it cannot publish, and until it is [checked]. */
internal data class PublishAccount(val environmentId: String?, val name: String? = null, val checked: Boolean = false)

private const val ASK_GITHUB_AGAIN_MS = 5_000L

/**
 * The account [environmentId] can publish with. Another computer's account is never shown for it. A computer without one is
 * asked again when the app returns, and every few seconds while [publishing] is on: the person is told to sign in there.
 */
@Composable
internal fun rememberPublishAccount(rpc: LiveViewHostRpc?, environmentId: String?, wanted: Boolean, publishing: Boolean): PublishAccount {
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val waiting by rememberUpdatedState(publishing)
    val account by produceState(PublishAccount(environmentId), rpc, environmentId, wanted) {
        value = PublishAccount(environmentId)
        if (!wanted || rpc == null || environmentId == null) return@produceState
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            while (value.name == null) {
                value = PublishAccount(environmentId, loadPublishAccount(rpc, environmentId), checked = true)
                if (value.name != null) break
                delay(ASK_GITHUB_AGAIN_MS)
                snapshotFlow { waiting }.first { it }
            }
        }
    }
    return account.takeIf { it.environmentId == environmentId } ?: PublishAccount(environmentId)
}

@Composable
internal fun PublishToGitHubCard(account: PublishAccount, checked: Boolean, enabled: Boolean, onChange: (Boolean) -> Unit) {
    val colors = GoatTheme.colors
    NewTaskGroupedCard {
        Row(
            modifier = Modifier.fillMaxWidth().heightIn(min = 64.dp).toggleable(checked, enabled = enabled, role = Role.Switch, onValueChange = onChange)
                .padding(horizontal = 16.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(stringResource(R.string.b25a1_publish_title), style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
                val detail = when {
                    account.name != null -> stringResource(R.string.b25a1_publish_detail, account.name)
                    account.checked -> stringResource(R.string.b25a1_publish_not_ready)
                    else -> stringResource(R.string.b25a1_publish_checking)
                }
                Text(detail, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            }
            Switch(
                checked = checked,
                onCheckedChange = null,
                enabled = enabled,
                colors = SwitchDefaults.colors(checkedTrackColor = colors.switchActiveTrack, checkedThumbColor = colors.switchActiveThumb),
            )
        }
    }
    if (checked) Text(stringResource(R.string.b25a1_publish_folder_note), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
}

/** Shows how the publisher gets on, and leaves the screen with [onLeave] once the project is there. */
@Composable
internal fun NewProjectProgress(publisher: NewProjectPublisher, onLeave: () -> Unit) {
    val state by publisher.state.collectAsStateWithLifecycle()
    // Leaving now would hide whether the repository was made.
    BackHandler(enabled = state.isRunning) {}
    // A refusal from an earlier visit is not this project's; one shown before the phone turned is.
    var opened by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(Unit) {
        if (!opened) publisher.consume()
        opened = true
    }
    val leave = { publisher.consume(); onLeave() }
    LaunchedEffect(state) { if (state == NewProjectState.Done(null)) leave() }
    val line = when (val now = state) {
        NewProjectState.Creating -> stringResource(R.string.b25a1_publish_creating)
        is NewProjectState.Publishing -> stringResource(R.string.b25a1_publish_running, now.repository)
        is NewProjectState.NotCreated -> if (now.unanswered) stringResource(R.string.b25a1_create_unanswered) else now.message
        else -> null
    }
    line?.let { Text(it, style = MaterialTheme.typography.bodyMedium, color = GoatTheme.colors.foregroundMuted) }
    val alert = when (val now = state) {
        is NewProjectState.NotPublished -> NewTaskAlert(
            stringResource(R.string.b25a1_publish_failed_title),
            listOfNotNull(
                if (now.unanswered) stringResource(R.string.b25a1_publish_unanswered) else now.message,
                now.commitError?.let { stringResource(R.string.b25a1_no_first_commit) + "\n" + it },
            ).joinToString("\n\n"),
        )
        is NewProjectState.Done -> now.commitError?.let { NewTaskAlert(stringResource(R.string.b25a1_no_first_commit), it) }
        else -> null
    }
    alert?.let { NewTaskAlertDialog(it, onDismiss = leave) }
}
