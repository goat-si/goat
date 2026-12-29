package si.goat.mobile

import android.content.Intent
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.push.NotificationReplyActionReceiver
import si.goat.mobile.core.push.NotificationRequestKind
import si.goat.mobile.core.push.notificationRequestKind
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.CutoverPairedMachineRecord
import si.goat.mobile.core.storage.CutoverPairedMachineStore
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.threads.detail.ThreadLogFactsStore
import java.util.concurrent.atomic.AtomicInteger

/**
 * RED -> GREEN regression tests for Wave 2 Batch 1 Android P0 #2d and P0 #3.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = android.app.Application::class)
class Wave2Batch1P0RegressionTest {

    private class MapSecretStore : SecureSecretStore {
        val entries = LinkedHashMap<String, String>()
        override fun contains(key: String): Boolean = entries.containsKey(key)
        override fun getString(key: String): String? = entries[key]
        override fun putString(key: String, value: String): Boolean {
            entries[key] = value
            return true
        }
        override fun remove(key: String): Boolean = entries.remove(key) != null
    }

    @Before
    fun setUp() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
        ThreadLogFactsStore.clearAllForTests()
    }

    @After
    fun tearDown() {
        NotificationReplyActionReceiver.clearTestOverrides()
        Dispatchers.resetMain()
    }

    @Test
    fun p0_2d_notificationReplyActionReceiverAwaitsCutoverBeforeDispatching() = runTest {
        val pc = Beta26Computer.start(this).apply {
            inbox(
                org.json.JSONObject()
                    .put("id", "pending:thr-cold:req-cold-1")
                    .put("kind", "approval")
                    .put("source", "pending_request")
                    .put("title", "Run command")
                    .put("context", "make test")
                    .put("from", org.json.JSONObject().put("threadId", "thr-cold").put("threadTitle", "Builder"))
                    .put("status", "open")
                    .put("createdAt", Beta26Computer.AT)
                    .put("updatedAt", Beta26Computer.AT)
                    .put("dock", org.json.JSONObject().put("threadId", "thr-cold").put("requestId", "req-cold-1"))
                    .put(
                        "pending",
                        org.json.JSONObject()
                            .put("threadId", "thr-cold")
                            .put("requestId", "req-cold-1")
                            .put("kind", "approval")
                            .put(
                                "approval",
                                org.json.JSONObject()
                                    .put("kind", "command")
                                    .put("prompt", "make test")
                                    .put(
                                        "options",
                                        org.json.JSONArray()
                                            .put(org.json.JSONObject().put("decision", "accept").put("label", "Approve"))
                                            .put(org.json.JSONObject().put("decision", "decline").put("label", "Deny")),
                                    ),
                            ),
                    ),
            )
        }
        val item = pc.client.inboxQueue.value.items.single()
        assertEquals("req-cold-1", item.requestId)
        assertTrue("Expected item.canOperate=true, got $item", item.canOperate)
        assertEquals("Expected accept+decline options, got $item", listOf("accept", "decline"), item.approvalOptions?.map { it.decision })
        assertEquals("Expected NotificationRequestKind.APPROVAL, got $item", si.goat.mobile.core.push.NotificationRequestKind.APPROVAL, item.notificationRequestKind())

        val cutoverFlow = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.Running)
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.DEV,
            cutoverState = cutoverFlow,
            underlyingProvider = { pc.client },
            ioDispatcher = Dispatchers.IO,
        )
        val context = RuntimeEnvironment.getApplication()
        NotificationReplyActionReceiver.clientOverrideForTests = { gated }
        val intent = Intent(NotificationReplyActionReceiver.ACTION_QUICK_APPROVE).setPackage(context.packageName)
            .putExtra(NotificationReplyActionReceiver.EXTRA_ENVIRONMENT_ID, Beta26Computer.ENV)
            .putExtra(NotificationReplyActionReceiver.EXTRA_THREAD_ID, "thr-cold")
            .putExtra(NotificationReplyActionReceiver.EXTRA_REQUEST_ID, "req-cold-1")
            .putExtra(NotificationReplyActionReceiver.EXTRA_REQUEST_KIND, "approval")
            .putExtra(NotificationReplyActionReceiver.EXTRA_ALERT_KIND, "needs_you")

        val baselineSubs = cutoverFlow.subscriptionCount.value
        NotificationReplyActionReceiver().onReceive(context, intent)
        withContext(Dispatchers.Default) {
            withTimeout(5_000L) { cutoverFlow.subscriptionCount.first { it > baselineSubs } }
        }
        cutoverFlow.value = CutoverMigrationState.NoLegacyData
        pc.await("approval dispatched after cutover settles (rpcs=${pc.bridge.sentRpcs.map { it.method + ":" + it.paramsJson }}, wrapped=${gated.wrappedCoreClient != null})") {
            pc.sent("resolve_request").any { it.optString("requestId") == "req-cold-1" }
        }
        val sent = pc.sent("resolve_request").first { it.optString("requestId") == "req-cold-1" }
        assertEquals("accept", sent.optString("outcome"))
    }

    @Test
    fun p0_2d_notificationReplyActionReceiverFailsClosedWhenCutoverFails() = runTest {
        val providerCalls = AtomicInteger(0)
        val cutoverFlow = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.Running)
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.DEV,
            cutoverState = cutoverFlow,
            underlyingProvider = {
                providerCalls.incrementAndGet()
                error("underlyingProvider must not be invoked when cutover fails")
            },
            ioDispatcher = Dispatchers.IO,
        )
        val context = RuntimeEnvironment.getApplication()
        NotificationReplyActionReceiver.clientOverrideForTests = { gated }
        NotificationReplyActionReceiver.runSynchronouslyForTests = true
        val intent = Intent(NotificationReplyActionReceiver.ACTION_QUICK_APPROVE).setPackage(context.packageName)
            .putExtra(NotificationReplyActionReceiver.EXTRA_ENVIRONMENT_ID, "env-1")
            .putExtra(NotificationReplyActionReceiver.EXTRA_THREAD_ID, "thr-1")
            .putExtra(NotificationReplyActionReceiver.EXTRA_REQUEST_ID, "req-fail-1")
            .putExtra(NotificationReplyActionReceiver.EXTRA_REQUEST_KIND, "approval")
            .putExtra(NotificationReplyActionReceiver.EXTRA_ALERT_KIND, "needs_you")

        val settleJob = launch(Dispatchers.Default) {
            delay(50L)
            cutoverFlow.value = CutoverMigrationState.Failed("keystore_locked")
        }
        NotificationReplyActionReceiver().onReceive(context, intent)
        settleJob.join()
        assertEquals(0, providerCalls.get())
    }

    @Test
    fun p0_3_androidExplicitDialsNonHomePairedHostOnThreadOpen() = runTest {
        val store = MapSecretStore()
        fun rec(envId: String, label: String, ch: Char) = CutoverPairedMachineRecord(
            environmentId = envId,
            label = label,
            nodeId = ch.toString().repeat(26),
            remoteNoisePubB64 = "serverNoisePub${ch}00000000000000000000000000000",
            deviceId = "dev-$envId",
            relays = listOf("wss://158-180-76-7.sslip.io"),
            direct = emptyList(),
            routeKind = ConnectionRouteKind.PEN_RELAY,
            phoneKeyRef = null,
        )
        CutoverPairedMachineStore(store).savePairedMachines(
            listOf(
                rec("env-home", "Home Mac", 'a'),
                rec("env-second", "Second Mac", 'b'),
                rec("env-third", "Third Mac", 'c'),
            ),
        )
        store.entries["goat.pen.identity.v1"] = "sharedNativeIdentityKey00000000000000000000"
        val bridge = FakeNativeClientBridge()
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            clockMs = { 1_766_112_510_000L },
        )
        runCurrent()

        // Ensure env-third was NOT auto-dialed at startup (home + 1 direct cap leaves 3rd offline),
        // or disconnect/clear if needed so env-third is definitely disconnected before opening its thread.
        assertFalse(
            "Third paired machine should not be auto-dialed at startup",
            bridge.openedManagedSockets.any { it.first == "env-third" },
        )

        // Opening a thread on the disconnected non-home paired machine must explicitly dial it.
        client.observeThread("env-third::thr-remote-3")
        runCurrent()

        assertTrue(
            "Opening a thread on a disconnected non-home paired machine must explicitly dial it",
            bridge.openedManagedSockets.any { it.first == "env-third" },
        )
    }
}
