package si.goat.mobile.core.persistence

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.launch
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.OAuthCallbackClient
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.push.ClientPresenceClient
import si.goat.mobile.core.push.PushRegistrationClient
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.GoatCoreClientWrapper
import si.goat.mobile.core.transport.FleetHubClient
import si.goat.mobile.features.artifacts.ArtifactParityHost
import si.goat.mobile.features.bots.GoatBotLibraryClient
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.features.devtools.LiveTerminalStreamClient
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.library.GoatLibraryClient
import si.goat.mobile.features.library.GoatMemoryClient
import si.goat.mobile.features.library.GoatRemoteMachinesSource
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.ThreadControlOperationsClient
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.ThreadsTerminalClient

/**
 * Compile-time zero-reflection wrapper over [CutoverGatedGoatCoreClient] that overlays the
 * lightweight L1 [HotShellDiskSnapshot] onto a single shared hot [workspace] [StateFlow] while
 * `.so` / Keystore / SQLite live client hydration and initial socket connect are in flight, then
 * latches permanently onto live data once authoritative live threads or a connected/auth-expired
 * host state arrives. The saved threads then leave computer by computer ([SavedThreadsHandover]).
 *
 * Fail-closed guarantee (`AND-P0-2`): if [cutoverState] enters [CutoverMigrationState.Failed] or
 * [CutoverMigrationState.Incomplete], the overlay yields immediately to [gated] so retryable
 * cutover failure UI is never masked by cached threads.
 */
internal class HotShellOverlayGoatCoreClient(
    private val gated: CutoverGatedGoatCoreClient,
    private val cutoverState: StateFlow<CutoverMigrationState>,
    private val hotShellWorkspace: StateFlow<WorkspaceSnapshot?>,
    scope: CoroutineScope,
    private val dispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val onClearHotShell: () -> Unit = {},
) : GoatCoreClient by gated,
    GoatCoreClientWrapper,
    ArtifactParityHost by gated,
    GoatBotRosterClient by gated,
    ThreadsTerminalClient by gated,
    LiveTerminalStreamClient by gated,
    PushRegistrationClient by gated,
    ClientPresenceClient by gated,
    OAuthCallbackClient by gated,
    InboxQueueClient by gated,
    ThreadsListActionsClient by gated,
    ThreadExtendedActionsClient by gated,
    ThreadControlOperationsClient by gated,
    ThreadsListClient by gated,
    FleetHubClient by gated,
    GoatLibraryClient by gated,
    GoatMemoryClient by gated,
    GoatBotLibraryClient by gated,
    GoatRemoteMachinesSource by gated,
    LiveViewHostRpc by gated {

    override val wrappedCoreClient: GoatCoreClient get() = gated

    private val mergeLock = Any()
    private var liveAuthoritativeLatched = false
    private val handover = SavedThreadsHandover()
    private var handoverEnd: Pair<Set<String>, Job>? = null

    private val _workspace = MutableStateFlow(
        computeMergedLocked(gated.workspace.value, hotShellWorkspace.value, cutoverState.value),
    )

    override val workspace: StateFlow<WorkspaceSnapshot> = _workspace.asStateFlow()

    init {
        // Single serialized producer feeding `_workspace` so all UI/VM collectors observe one
        // consistent stream with zero cold-collector latch races.
        scope.launch(dispatcher) {
            combine(gated.workspace, hotShellWorkspace, cutoverState, gated.mainListFill) { live, _, _, fill -> live to fill }.collect { (live, fill) ->
                publish()
                endHandover(scope, synchronized(mergeLock) { handover.finished(live, fill) })
            }
        }
    }

    /** [workspace] with everything that is known now, also what the collector above has not reached yet. */
    fun workspaceNow(): StateFlow<WorkspaceSnapshot> {
        publish()
        return workspace
    }

    private fun publish() = synchronized(mergeLock) {
        _workspace.value = computeMergedLocked(gated.workspace.value, hotShellWorkspace.value, cutoverState.value)
    }

    /** The last threads of a computer reach the list a moment after they were read. */
    private fun endHandover(scope: CoroutineScope, threadIds: Set<String>) {
        if (handoverEnd?.first == threadIds) return
        handoverEnd?.second?.cancel()
        handoverEnd = if (threadIds.isEmpty()) null else threadIds to scope.launch(dispatcher) {
            delay(HANDOVER_END_MS)
            synchronized(mergeLock) { handover.finish(threadIds) }
            publish()
        }
    }

    private fun computeMergedLocked(
        live: WorkspaceSnapshot,
        cached: WorkspaceSnapshot?,
        cutover: CutoverMigrationState,
    ): WorkspaceSnapshot {
        // Never mask a failed or incomplete cutover migration with cached L1 data.
        if (cutover is CutoverMigrationState.Failed || cutover is CutoverMigrationState.Incomplete) {
            return live
        }
        if (liveAuthoritativeLatched) return handover.merge(live, cached, gated.mainListFill.value)

        // Only latch once live emits real threads or reaches Connected/AuthExpired.
        // LiveGoatCoreClient starts as Disconnected with 0 threads before startStartupDialing() runs,
        // and offline boots stay Disconnected/Error with 0 threads — keep L1 threads visible in those
        // states while overlaying honest live connectionState/isOffline/hosts.
        val isLiveAuthoritative = cutover.allowsClientStartup && (
            live.threads.isNotEmpty() ||
                live.connectionState is CoreConnectionState.Connected ||
                live.connectionState is CoreConnectionState.AuthExpired
            )
        if (isLiveAuthoritative) {
            liveAuthoritativeLatched = true
            return handover.merge(live, cached, gated.mainListFill.value)
        }
        if (cached == null) return live
        if (!cutover.allowsClientStartup || live.connectionState is CoreConnectionState.Unbound) {
            return cached
        }
        return cached.copy(
            connectionState = live.connectionState,
            activeEnvironmentName = live.activeEnvironmentName ?: cached.activeEnvironmentName,
            hosts = if (live.hosts.isNotEmpty()) live.hosts else cached.hosts,
            isOffline = live.isOffline,
        )
    }

    override suspend fun clearVolatileCache(): CoreActionResult {
        synchronized(mergeLock) { handover.forget() }
        onClearHotShell()
        return gated.clearVolatileCache()
    }

    override suspend fun promoteQueuedToSteer(threadId: String, inputId: String): CoreActionResult =
        gated.promoteQueuedToSteer(threadId, inputId)

    override suspend fun getThreadPersistenceState(threadId: String) =
        gated.getThreadPersistenceState(threadId)

    override suspend fun setThreadPersistenceEnabled(threadId: String, enabled: Boolean) =
        gated.setThreadPersistenceEnabled(threadId, enabled)

    private companion object {
        /** Longer than the list waits before it shows new cards. */
        const val HANDOVER_END_MS = 1_500L
    }
}
