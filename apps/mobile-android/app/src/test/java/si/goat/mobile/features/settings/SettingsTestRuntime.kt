package si.goat.mobile.features.settings

import si.goat.mobile.testsupport.InMemorySecretStore
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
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
import si.goat.mobile.features.settings.diagnostics.SettingsCrashLogSnapshot
import si.goat.mobile.features.settings.diagnostics.SettingsCrashRecord
import si.goat.mobile.features.settings.diagnostics.SettingsDiagnosticsCopy
import si.goat.mobile.features.settings.diagnostics.SettingsDiagnosticsViewModel
import si.goat.mobile.features.settings.notifications.SettingsAgentAlertScope
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation
import java.util.concurrent.ConcurrentHashMap

@OptIn(ExperimentalCoroutinesApi::class)
internal fun TestScope.attachLiveClient(
    bridge: FakeNativeClientBridge,
    dispatcher: kotlinx.coroutines.CoroutineDispatcher,
    envId: String = "env-hub-1",
): Pair<LiveGoatCoreClient, String> {
    val appContext = RuntimeEnvironment.getApplication()
    val store = InMemorySecretStore()
    store.putString(
        LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
        JSONArray().put(
            JSONObject()
                .put("environmentId", envId)
                .put("label", "Mac Studio")
                .put("nodeId", "node-$envId")
                .put("remoteNoisePubB64", ApprovalCodec.encode(ByteArray(32) { 0x11 }))
                .put("deviceId", "phone-dev-1")
                .put("relays", JSONArray().put("wss://relay.example"))
                .put("direct", JSONArray()),
        ).toString(),
    )
    val client = LiveGoatCoreClient(
        penChannel = PenChannel.DEV,
        bridge = bridge,
        secretStore = store,
        ioDispatcher = dispatcher,
        applicationContext = appContext,
    )
    runCurrent()
    SettingsSuiteViewModelHolder().forClient(client, appContext)
    val socketId = bridge.openedManagedSockets.last().second.socketId
    bridge.emitChange(
        NativeClientChange(
            revision = 1L,
            kind = NativeChangeKind.SOCKET_STATE_CHANGED,
            environmentId = envId,
            socketId = socketId,
            attachmentEpoch = 1L,
            connected = true,
        ),
    )
    runCurrent()
    return client to socketId
}
