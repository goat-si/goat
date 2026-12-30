package si.goat.mobile

import kotlinx.coroutines.flow.MutableStateFlow
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardMetadata
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.crash.CrashCaptureManager
import si.goat.mobile.features.settings.diagnostics.CompositeSettingsCrashLogSource
import si.goat.mobile.features.threads.LiveThreadCardParser
import si.goat.mobile.preview.PreviewGoatCoreClient
import java.util.concurrent.ConcurrentHashMap

/**
 * Beta .17 silent wire-bug regression suite (`Android-Beta17-Silent-Wire-Cards-Diag`):
 * - `[Android P0-3]`: `LiveThreadCardParser` canonical `workspace.root`, `workspace.worktreePath`,
 *   `engine.cwd`, `checkout.mainRoot`, `capabilities` / `canOpenTerminal` + cold-start terminal polling.
 * - `[Android P1-1]`: `LiveGoatCoreClientCardMetadata` canonical `kind == "bot"` (with legacy
 *   `botSession` fallback only when `kind` is absent).
 * - `[Android P1-3]`: `SettingsSuiteDestinations` + `CompositeSettingsCrashLogSource` wiring
 *   `CrashCaptureManager` alongside `AndroidExitInfoCrashLogSource` with redaction & clear parity.
 */
internal fun makeRuntime(
    hosts: List<PersistedPairedHost>,
    bridge: FakeNativeClientBridge,
    dispatcher: kotlinx.coroutines.CoroutineDispatcher,
    clockMs: () -> Long,
): LiveGoatCoreClientRuntime {
    val hostsById = hosts.associateBy { it.environmentId }
    val workspace = MutableStateFlow(
        WorkspaceSnapshot(
            connectionState = CoreConnectionState.Disconnected,
            activeEnvironmentName = hosts.firstOrNull()?.label,
            accountInitial = "G",
            needsYouCount = 0,
            bots = emptyList(),
            threads = emptyList(),
            inboxItems = emptyList(),
            librarySections = emptyList(),
            hosts = hosts.mapIndexed { idx, h ->
                HostConnectionSummary(
                    id = h.environmentId,
                    name = h.label,
                    routeKind = h.routeKind,
                    endpointSummary = "Relay",
                    isActive = idx == 0,
                    isOnline = false,
                )
            },
        ),
    )
    return LiveGoatCoreClientRuntime(
        penChannel = PenChannel.RELEASE,
        bridge = bridge,
        workspaceFlow = workspace,
        pairingFlow = MutableStateFlow(PreviewGoatCoreClient().pairingState.value),
        threadFlows = ConcurrentHashMap(),
        streamingDeltaFlows = ConcurrentHashMap(),
        hostLookup = { hostsById[it] },
        allHostsProvider = { hosts },
        ioDispatcher = dispatcher,
        clockMs = clockMs,
    )
}
