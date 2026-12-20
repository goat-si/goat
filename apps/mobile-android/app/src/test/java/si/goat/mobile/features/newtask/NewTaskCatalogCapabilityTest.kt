package si.goat.mobile.features.newtask

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.FakeNativeClientBridge
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.core.rpc.UnboundGoatCoreClient

/**
 * N18-201: [si.goat.mobile.core.models.GoatCoreClient.supportsNewTaskCatalog] is a plain capability property:
 * true on PreviewGoatCoreClient, false on LiveGoatCoreClient and UnboundGoatCoreClient, and forwarded
 * by CutoverGatedGoatCoreClient without creating a client or touching a store while gated.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class NewTaskCatalogCapabilityTest {

    @Test
    fun coreClientImplementationsReportExplicitNewTaskCatalogCapability() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        assertTrue(PreviewGoatCoreClient().supportsNewTaskCatalog)
        assertFalse(UnboundGoatCoreClient().supportsNewTaskCatalog)

        val live = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = FakeNativeClientBridge(),
            ioDispatcher = dispatcher,
        )
        assertTrue(live.supportsNewTaskCatalog)
    }

    @Test
    fun cutoverGatedClientForwardsCapabilityWithoutCreatingClientWhileGated() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val cutoverState = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.Pending)
        var providerInvocations = 0
        val gatedPreview = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.DEV,
            cutoverState = cutoverState,
            underlyingProvider = {
                providerInvocations += 1
                PreviewGoatCoreClient()
            },
            scope = backgroundScope,
            ioDispatcher = dispatcher,
        )
        runCurrent()

        assertFalse(gatedPreview.supportsNewTaskCatalog)
        assertEquals("Reading supportsNewTaskCatalog while gated must not invoke underlyingProvider", 0, providerInvocations)

        cutoverState.value = CutoverMigrationState.NoLegacyData
        runCurrent()

        assertEquals(1, providerInvocations)
        assertTrue(gatedPreview.supportsNewTaskCatalog)

        val liveState = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData)
        val gatedUnbound = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.DEV,
            cutoverState = liveState,
            underlyingProvider = { UnboundGoatCoreClient() },
            scope = backgroundScope,
            ioDispatcher = dispatcher,
        )
        runCurrent()
        assertFalse(gatedUnbound.supportsNewTaskCatalog)
    }
}
