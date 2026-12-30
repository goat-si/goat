package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.preview.PreviewGoatCoreClient
import java.util.concurrent.ConcurrentHashMap

@OptIn(ExperimentalCoroutinesApi::class)
abstract class Beta9ThreadsNotesBotsFixtures {
    internal fun makeRuntime(
        bridge: FakeNativeClientBridge = FakeNativeClientBridge(),
        dispatcher: kotlinx.coroutines.CoroutineDispatcher = UnconfinedTestDispatcher(),
        clockMs: () -> Long = { 1_770_000_000_000L },
    ): LiveGoatCoreClientRuntime = LiveGoatCoreClientRuntime(
        penChannel = PenChannel.DEV,
        bridge = bridge,
        workspaceFlow = MutableStateFlow(PreviewGoatCoreClient().workspace.value),
        pairingFlow = MutableStateFlow(PreviewGoatCoreClient().pairingState.value),
        threadFlows = ConcurrentHashMap(),
        streamingDeltaFlows = ConcurrentHashMap(),
        hostLookup = { null },
        allHostsProvider = { emptyList() },
        ioDispatcher = dispatcher,
        clockMs = clockMs,
    )
}
