package si.goat.mobile.features.settings

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.FakeNativeClientBridge
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.settings.notifications.SettingsAgentAlertScope

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class UnavailableSettingsDispatchTest {
    @After fun tearDown() { RustWave2SettingsAdapter.resetForTests() }

    @Test
    fun neverSendsDefaultSnapshotToConnectedComputer() = runTest {
        RustWave2SettingsAdapter.setOverridesForTests(storeFactory = { UnavailableSettingsStore() })
        val values = mutableMapOf<String, String>()
        val secrets = object : SecureSecretStore {
            override fun getString(key: String) = values[key]
            override fun putString(key: String, value: String): Boolean { values[key] = value; return true }
            override fun remove(key: String) = values.remove(key) != null
            override fun contains(key: String) = values.containsKey(key)
        }
        secrets.putString(LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS, JSONArray().put(
            JSONObject().put("environmentId", "env-hub-1").put("label", "Host").put("nodeId", "node-env-hub-1")
                .put("remoteNoisePubB64", ApprovalCodec.encode(ByteArray(32) { 0x11 })).put("deviceId", "phone-dev-1")
                .put("relays", JSONArray().put("wss://relay.example")).put("direct", JSONArray()),
        ).toString())
        val bridge = FakeNativeClientBridge()
        val appContext = RuntimeEnvironment.getApplication()
        val client = LiveGoatCoreClient(penChannel = PenChannel.DEV, bridge = bridge, secretStore = secrets,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler), applicationContext = appContext)
        runCurrent()
        SettingsSuiteViewModelHolder().forClient(client, appContext)
        val socketId = bridge.openedManagedSockets.last().second.socketId
        bridge.emitChange(NativeClientChange(revision = 1L, kind = NativeChangeKind.SOCKET_STATE_CHANGED,
            environmentId = "env-hub-1", socketId = socketId, attachmentEpoch = 1L, connected = true))
        bridge.emitInboundFrame("env-hub-1", socketId,
            """{"type":"settings","settings":{"notifications":{"agentScope":"owned_agents_only"}}}""")
        runCurrent()
        val service = client.settingsSuite as LiveSettingsSuiteService
        val result = service.setAgentAlertScope(SettingsAgentAlertScope.ALL_AGENTS)
        assertTrue(result is M4CResult.Failure)
        assertTrue(bridge.sentRpcs.none { it.method == "update_settings" })
    }
}
