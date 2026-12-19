package si.goat.mobile.core

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/**
 * Host call seam for per-thread header chrome state (capabilities, terminal count, scripts, sync).
 * Defaults to an empty flow so [UnboundGoatCoreClient] stays honest until the live runtime attaches.
 */
interface ThreadChromeHostCalls {
    /** Header chrome state for a single thread, scoped by [environmentId] when non-blank. */
    fun observeThreadChrome(
        threadId: String,
        environmentId: String = "",
    ): StateFlow<ThreadChromeSnapshot?> = emptyThreadChromeFlow

    companion object {
        private val emptyThreadChromeFlow: StateFlow<ThreadChromeSnapshot?> =
            MutableStateFlow<ThreadChromeSnapshot?>(null).asStateFlow()
    }
}

/** Deterministic in-memory [ThreadChromeHostCalls] store backing [PreviewGoatCoreClient]. */
internal class PreviewThreadChromeHost(
    private val workspaceProvider: () -> WorkspaceSnapshot,
) : ThreadChromeHostCalls {
    private val chromeFlows = ConcurrentHashMap<String, MutableStateFlow<ThreadChromeSnapshot?>>()

    override fun observeThreadChrome(
        threadId: String,
        environmentId: String,
    ): StateFlow<ThreadChromeSnapshot?> {
        val ws = workspaceProvider()
        val resolvedEnvId = resolveEnvironmentId(ws, threadId, environmentId)
        val key = "$resolvedEnvId::$threadId"
        return chromeFlows.computeIfAbsent(key) {
            MutableStateFlow(
                PreviewThreadChromeFixtures.snapshot(
                    threadId = threadId,
                    summary = ws.threads.find {
                        it.id == threadId && (resolvedEnvId.isBlank() || it.environmentId == resolvedEnvId)
                    },
                    activeEnvironment = ws.activeEnvironmentName.orEmpty(),
                    environmentId = resolvedEnvId,
                    environmentLabel = ws.hosts.find { it.id == resolvedEnvId }?.name,
                ),
            )
        }.asStateFlow()
    }

    fun updateThreadChrome(
        threadId: String,
        snapshot: ThreadChromeSnapshot?,
        environmentId: String = snapshot?.environmentId.orEmpty(),
    ) {
        val ws = workspaceProvider()
        val resolvedEnvId = resolveEnvironmentId(ws, threadId, environmentId)
        val key = "$resolvedEnvId::$threadId"
        chromeFlows.computeIfAbsent(key) { MutableStateFlow(snapshot) }.value = snapshot
    }

    private fun resolveEnvironmentId(
        ws: WorkspaceSnapshot,
        threadId: String,
        environmentId: String,
    ): String = environmentId.takeIf { it.isNotBlank() }
        ?: ws.threads.find { it.id == threadId }?.environmentId?.takeIf { it.isNotBlank() }
        ?: (ws.connectionState as? CoreConnectionState.Connected)?.environmentId
        ?: ws.hosts.firstOrNull { it.isActive }?.id
        ?: "host-mac-lan"
}
