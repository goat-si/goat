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
import kotlinx.coroutines.flow.collectLatest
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
 * Watches the folders a Files tree shows (`subscribe_workspace`). A folder can have changed after it was listed and
 * before the host watched it, so every folder is listed again once the host confirms a watch.
 */
internal class FilesWorkspaceWatch(
    private val rpc: LiveViewHostRpc,
    /** The id a scope has now: a reconnect replays the watch under a new one. */
    private val currentSubId: (environmentId: String, scopeId: String) -> String?,
    /** Drops a watch that was noted for replay but never sent. It has no id of the host yet, so only its scope names it. */
    private val forget: (environmentId: String, scopeId: String) -> Unit,
) {
    private data class Watch(val environmentId: String, val scopeId: String, val firstSubId: String, val directories: Set<String>)

    private var watch: Watch? = null
    private var confirmedSubId: String? = null

    private val Watch.subId: String get() = currentSubId(environmentId, scopeId) ?: firstSubId

    /** True when the folders are watched; false when the machine cannot be reached now, and the caller tries again. */
    fun watch(target: LiveFilesTarget, directories: Collection<String>): Boolean {
        val wanted = directories.take(MAX_DIRECTORIES).toSet()
        val before = watch
        if (before?.directories == wanted) return true
        val environment = target.transportEnvId?.takeIf { it.isNotBlank() } ?: return false
        if (target.cwd == ".") return false
        val scopeId = "files-watch:$environment:${instances.incrementAndGet()}"
        val params = JSONObject().put("cwd", target.cwd).put("directories", JSONArray(wanted.toList())).apply {
            target.rawThreadId?.let { put("threadId", it) }
            target.machineRef?.let { put("machine", it) }
        }
        val subId = rpc.subscribeLiveViewTopicWithId(scopeId, environment, GitLiveSubscriptionController.TOPIC_SUBSCRIBE_WORKSPACE, params)
        if (subId == null) {
            // It would be replayed after a reconnect with nobody to end it.
            forget(environment, scopeId)
            return false
        }
        watch = Watch(environment, scopeId, subId, wanted)
        confirmedSubId = null
        before?.let(::end)
        return true
    }

    fun stop() {
        watch?.let(::end)
        watch = null
        confirmedSubId = null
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
                // A new watch, or one replayed under another id because the machine was away.
                val isNew = frame.subId != confirmedSubId
                confirmedSubId = frame.subId
                if (isNew) current.directories else emptySet()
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
            fun coordinator() = LiveHostRuntimeRegistry.resolve(coreClient)?.rpcCoordinator
            val watch = FilesWorkspaceWatch(
                rpc,
                currentSubId = { environmentId, scopeId -> coordinator()?.subscriptionIdForScope(environmentId, scopeId) },
                forget = { environmentId, scopeId -> coordinator()?.removeScope(environmentId, scopeId) },
            )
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
    viewModel.uiState.map { it.snapshot }.filter { it != null }.distinctUntilChanged().collectLatest {
        // After the background the screen is back before its machine is.
        while (!watch.watch(viewModel.resolveLiveFilesTarget(), viewModel.shownDirectories())) delay(RETRY_MS)
    }
}

private const val SETTLE_MS = 150L
private const val RETRY_MS = 2_000L
