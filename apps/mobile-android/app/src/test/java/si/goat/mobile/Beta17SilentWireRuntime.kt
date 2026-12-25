package si.goat.mobile

import si.goat.mobile.testsupport.mainSource
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.app.GoatNativeApplication
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardMetadata
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.crash.AtomicBoundedCrashStore
import si.goat.mobile.crash.CrashCaptureManager
import si.goat.mobile.crash.InMemoryCrashOptInStore
import si.goat.mobile.features.devtools.LiveThreadsTerminalsStore
import si.goat.mobile.features.devtools.TerminalStatus
import si.goat.mobile.features.settings.diagnostics.CompositeSettingsCrashLogSource
import si.goat.mobile.features.settings.diagnostics.CrashCaptureManagerCrashLogSource
import si.goat.mobile.features.settings.diagnostics.InMemoryDiagnosticsClearCutoffStore
import si.goat.mobile.features.settings.diagnostics.SettingsCrashLogSnapshot
import si.goat.mobile.features.settings.diagnostics.SettingsCrashRecord
import si.goat.mobile.features.settings.diagnostics.SettingsDiagnosticsCrashState
import si.goat.mobile.features.settings.diagnostics.SettingsDiagnosticsViewModel
import si.goat.mobile.features.settings.diagnostics.SettingsStartupCrashLogStatus
import si.goat.mobile.features.threads.LiveThreadCardParser
import si.goat.mobile.features.threads.list.ThreadsBotVisibility
import si.goat.mobile.preview.PreviewGoatCoreClient
import java.io.File
import java.nio.file.Files
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong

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
