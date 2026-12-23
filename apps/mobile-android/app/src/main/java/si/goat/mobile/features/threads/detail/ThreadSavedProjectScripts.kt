package si.goat.mobile.features.threads.detail

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.features.devtools.PendingTerminalLaunch
import si.goat.mobile.features.devtools.PendingTerminalLaunchTarget
import si.goat.mobile.features.devtools.projectScriptTerminalInput
import si.goat.mobile.features.devtools.stagePendingTerminalLaunch
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.settings.projectoverview.ProjectDetails
import si.goat.mobile.features.settings.projectoverview.ProjectDetailsCodec
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.navigation.GoatThreadRef

/** The scripts a person saved in GOAT for a project. On the computer they replace those of its `goat.json`. */
internal object ThreadSavedProjectScripts {
    /** An older computer may never answer, and then the file alone decides. */
    private const val ANSWER_WAIT_MS = 5_000L
    private const val ASK_AGAIN_MS = 60_000L
    private val askedAtMs = ConcurrentHashMap<String, Long>()
    private val projects = MutableStateFlow<Map<String, List<ProjectDetails>>>(emptyMap())
    private val listener: (String, JSONObject) -> Unit = { environmentId, frame ->
        ProjectDetailsCodec.parseFrame(frame)?.let { listed -> projects.update { it + (environmentId to listed) } }
    }

    /** Null when the project is not known here. */
    suspend fun projectOf(coreClient: GoatCoreClient, environmentId: String, threadKey: String, workspaceRoot: String): ProjectDetails? {
        HostLiveFeatureFrameBus.register(listener) // The bus keeps one copy.
        val listed = projects.value[environmentId] ?: ask(coreClient, environmentId) ?: return null
        val projectId = (coreClient as? ThreadsListClient)?.threadsListMetadata?.value?.get(threadKey)?.projectId?.takeIf { it.isNotBlank() }
        val root = workspaceRoot.trimEnd('/', '\\')
        return listed.firstOrNull { it.id == projectId } ?: listed.firstOrNull { it.workspaceRoot.trimEnd('/', '\\') == root }
    }

    fun menuItems(project: ProjectDetails): List<ThreadProjectScript> = project.scripts.map { script ->
        val label = ThreadChromeSnapshot.projectScriptMenuLabel(
            name = script.name, runOnWorktreeCreate = script.runOnWorktreeCreate, runOnSettle = script.runOnSettle, runAsCheck = script.runAsCheck,
        )
        ThreadProjectScript(id = script.id, label = label, command = script.command, isSavedInGoat = true)
    }

    /** The terminal looks a script up in `goat.json`. One that is saved in GOAT is not there, so it brings its command along. */
    fun stageIfSaved(ref: GoatThreadRef, scripts: List<ThreadProjectScript>, scriptId: String) {
        val script = scripts.firstOrNull { it.id == scriptId && it.isSavedInGoat } ?: return
        stage(ref, script)
    }

    private fun stage(ref: GoatThreadRef, script: ThreadProjectScript) = stagePendingTerminalLaunch(
        PendingTerminalLaunchTarget(environmentId = ref.environmentId, threadId = ref.threadId, terminalId = script.id),
        PendingTerminalLaunch(cwd = "", initialInput = projectScriptTerminalInput(script.command), title = script.label),
    )

    /** A subscription answers with the whole list at once. The app's own one may have done so before this listened. */
    private suspend fun ask(coreClient: GoatCoreClient, environmentId: String): List<ProjectDetails>? {
        val rpc = coreClient as? LiveViewHostRpc ?: return null
        val now = System.currentTimeMillis()
        if (now - (askedAtMs[environmentId] ?: 0L) < ASK_AGAIN_MS) return null
        askedAtMs[environmentId] = now
        val subscription = rpc.subscribeLiveViewTopicWithId("thread-scripts:$environmentId", environmentId, LiveGoatCoreClient.TOPIC_SUBSCRIBE_PROJECTS, null)
            ?: return null
        return try {
            withTimeoutOrNull(ANSWER_WAIT_MS) { projects.first { environmentId in it }[environmentId] }
        } finally {
            rpc.unsubscribeLiveViewTopic(environmentId, subscription)
        }
    }

    internal fun clearForTests() {
        projects.value = emptyMap()
        askedAtMs.clear()
    }
}
