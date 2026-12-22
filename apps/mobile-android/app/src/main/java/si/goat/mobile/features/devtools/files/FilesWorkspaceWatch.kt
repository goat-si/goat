package si.goat.mobile.features.devtools.files

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.git.GitLiveSubscriptionController
import si.goat.mobile.features.git.GitLiveSubscriptionStore
import si.goat.mobile.features.git.LiveHostRuntimeRegistry
import si.goat.mobile.features.git.WorkspaceChangedEvent
import si.goat.mobile.features.git.WorkspaceFrame
import si.goat.mobile.features.git.WorkspaceWatchingEvent
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.navigation.LocalWorkspacePaneVisible

/**
 * Watches the folders a Files tree shows (`subscribe_workspace`). A folder that was not watched until now can have
 * changed since it was listed, so it is listed again once the host confirms the watch.
 */
internal class FilesWorkspaceWatch(
    private val rpc: LiveViewHostRpc,
    /** The id a scope has now: a reconnect replays the watch under a new one. */
    private val currentSubId: (environmentId: String, scopeId: String) -> String?,
) {
    private data class Watch(val environmentId: String, val scopeId: String, val firstSubId: String, val directories: Set<String>)

    private var watch: Watch? = null
    private var confirmedSubId: String? = null
    private var unseen: Set<String> = emptySet()

    private val Watch.subId: String get() = currentSubId(environmentId, scopeId) ?: firstSubId

    fun watch(target: LiveFilesTarget, directories: Collection<String>) {
        val wanted = directories.take(MAX_DIRECTORIES).toSet()
        val before = watch
        if (before?.directories == wanted) return
        val environment = target.transportEnvId?.takeIf { it.isNotBlank() } ?: return
        if (target.cwd == ".") return
        val scopeId = "files-watch:$environment:${instances.incrementAndGet()}"
        val params = JSONObject().put("cwd", target.cwd).put("directories", JSONArray(wanted.toList())).apply {
            target.rawThreadId?.let { put("threadId", it) }
            target.machineRef?.let { put("machine", it) }
        }
        val subId = rpc.subscribeLiveViewTopicWithId(scopeId, environment, GitLiveSubscriptionController.TOPIC_SUBSCRIBE_WORKSPACE, params) ?: return
        // A folder the old watch still covers misses nothing: the old one ends after the new one was asked for.
        unseen = wanted - before?.directories.orEmpty() + unseen.filter { it in wanted }
        watch = Watch(environment, scopeId, subId, wanted)
        confirmedSubId = null
        before?.let(::end)
    }

    fun stop() {
        watch?.let(::end)
        watch = null
        confirmedSubId = null
        unseen = emptySet()
    }

    private fun end(old: Watch) {
        runCatching { rpc.unsubscribeLiveViewTopic(old.environmentId, old.subId) }
    }

    /** The folders [frame] asks to list again; empty for a frame of another watch. */
    fun directoriesToReload(frame: WorkspaceFrame): Set<String> {
        val current = watch ?: return emptySet()
        if (frame.subId != current.subId) return emptySet()
        return when (frame) {
            is WorkspaceChangedEvent -> if (frame.overflow) current.directories else frame.directories.toSet()
            is WorkspaceWatchingEvent -> {
                // Confirmed under another id: the machine was away, and any folder can have changed meanwhile.
                val replayed = if (confirmedSubId == null) frame.subId != current.firstSubId else frame.subId != confirmedSubId
                confirmedSubId = frame.subId
                (if (replayed) current.directories else unseen).also { unseen = emptySet() }
            }
        }
    }

    companion object {
        /** `WORKSPACE_WATCH_DIRS_MAX` (goat2-contracts limits.rs). */
        internal const val MAX_DIRECTORIES = 1024
        private val instances = AtomicLong()
    }
}

/** Keeps the shown folders up to date while the screen is on. In the background the watch ends. */
@Composable
internal fun FilesWorkspaceWatchEffect(viewModel: FilesBrowserViewModel, coreClient: GoatCoreClient) {
    val rpc = coreClient as? LiveViewHostRpc ?: return
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val visible = LocalWorkspacePaneVisible.current
    LaunchedEffect(viewModel, coreClient, lifecycle, visible) {
        if (!visible) return@LaunchedEffect
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            val watch = FilesWorkspaceWatch(rpc) { environmentId, scopeId ->
                LiveHostRuntimeRegistry.resolve(coreClient)?.rpcCoordinator?.subscriptionIdForScope(environmentId, scopeId)
            }
            try {
                runFilesWorkspaceWatch(viewModel, watch, GitLiveSubscriptionStore.workspaceFrames)
            } finally {
                watch.stop()
            }
        }
    }
}

/** Runs until cancelled. Changes that arrive together are listed once. */
internal suspend fun runFilesWorkspaceWatch(
    viewModel: FilesBrowserViewModel,
    watch: FilesWorkspaceWatch,
    frames: Flow<WorkspaceFrame>,
): Unit = coroutineScope {
    val pending = LinkedHashSet<String>()
    var reloading = false
    launch {
        frames.collect { frame ->
            pending += watch.directoriesToReload(frame)
            if (pending.isEmpty() || reloading) return@collect
            reloading = true
            this@coroutineScope.launch {
                try {
                    while (pending.isNotEmpty()) {
                        delay(SETTLE_MS)
                        val directories = pending.toSet()
                        pending.clear()
                        viewModel.reloadChangedDirectories(directories)
                    }
                } finally {
                    reloading = false
                }
            }
        }
    }
    viewModel.uiState.map { it.snapshot }.filter { it != null }.distinctUntilChanged().collect {
        watch.watch(viewModel.resolveLiveFilesTarget(), viewModel.shownDirectories())
    }
}

private const val SETTLE_MS = 150L
