package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.transport.PairingLinkParser
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.ffi.PenPairingHttpResponse
import si.goat.mobile.features.pairing.pairing.PenPairingOutcome
import si.goat.mobile.features.pairing.pairing.PenPairingRequest
import si.goat.mobile.features.pairing.pairing.PenPairingView
import si.goat.mobile.core.storage.CutoverMachineHydrator
import si.goat.mobile.core.storage.CutoverPairedMachineRecord
import si.goat.mobile.core.storage.CutoverPairedMachineStore
import si.goat.mobile.core.storage.SecureSecretStore
import java.io.ByteArrayOutputStream
import java.io.DataOutputStream
import java.nio.charset.StandardCharsets

/**
 * Cutover round P0: machines restored from the RN app (#6773) carry their own `phoneKeyRef`
 * (`goat.pen.key.<publicKey>` or `goat.mobile.cloud.noiseKey.v1`). The host only knows the phone by
 * that key, so the live client must dial each restored machine with it, never with the shared
 * native identity (`goat.pen.identity.v1`), and must keep the reference when it rewrites the list.
 * Mirrors iOS `LiveGoatCoreClientPairing.loadPhoneIdentity(for:)` and the startup dial of every
 * offline paired machine in `LiveGoatCoreClient.swift`.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class M3IntAndroidCutoverDialTest {

    private companion object {
        const val KEY_REF_A = "goat.pen.key.pubKeyAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
        const val PRIV_A = "migratedPrivKeyA000000000000000000000000000"
        const val PRIV_CLOUD = "migratedCloudKey000000000000000000000000000"
        const val SHARED = "sharedNativeIdentityKey00000000000000000000"
        const val SHARED_KEY = "goat.pen.identity.v1"
    }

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

    private fun record(envId: String, label: String, node: Char, keyRef: String?) = CutoverPairedMachineRecord(
        environmentId = envId,
        label = label,
        nodeId = node.toString().repeat(26),
        remoteNoisePubB64 = "serverNoisePub${node}00000000000000000000000000000",
        deviceId = "dev-$envId",
        relays = listOf(RELAY),
        direct = emptyList(),
        routeKind = ConnectionRouteKind.PEN_RELAY,
        phoneKeyRef = keyRef,
    )

    @Test
    fun restoredMachinesEachDialWithTheirOwnMigratedKey() = runTest {
        val store = MapSecretStore()
        CutoverPairedMachineStore(store).savePairedMachines(
            listOf(
                record("env-studio", "Mac Studio", 'a', KEY_REF_A),
                record("env-cloud", "Cloud Mac", 'c', CutoverMachineHydrator.CLOUD_NOISE_KEY_V1),
            ),
        )
        store.entries[KEY_REF_A] = PRIV_A
        store.entries[CutoverMachineHydrator.CLOUD_NOISE_KEY_V1] = PRIV_CLOUD
        store.entries[SHARED_KEY] = SHARED
        val bridge = FakeNativeClientBridge()

        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            clockMs = { 1_766_112_510_000L },
        )
        runCurrent()

        val keysByEnv = bridge.openedManagedSockets.associate { (envId, req) -> envId to req.localNoiseKeyB64 }
        assertEquals("Each restored machine is dialed at startup", setOf("env-studio", "env-cloud"), keysByEnv.keys)
        assertEquals(PRIV_A, keysByEnv["env-studio"])
        assertEquals(PRIV_CLOUD, keysByEnv["env-cloud"])
        assertFalse("The shared native identity is never used for a restored machine", SHARED in keysByEnv.values)
        assertEquals("No new phone identity is minted for restored machines", 0, bridge.newIdentityCount)
        assertEquals(
            "Dialing the second machine does not relabel the active machine",
            "Mac Studio",
            client.workspace.value.activeEnvironmentName,
        )
    }

    @Test
    fun restoredMachineWithMissingKeyFailsClosedAndNamesTheMachine() = runTest {
        val store = MapSecretStore()
        CutoverPairedMachineStore(store).savePairedMachines(
            listOf(
                record("env-studio", "Mac Studio", 'a', KEY_REF_A),
                record("env-native", "Native Mac", 'b', null),
            ),
        )
        store.entries[SHARED_KEY] = SHARED
        val bridge = FakeNativeClientBridge()

        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            clockMs = { 1_766_112_510_000L },
        )
        runCurrent()

        assertFalse(
            "A restored machine whose migrated key is missing is never dialed with another key",
            bridge.openedManagedSockets.any { it.first == "env-studio" },
        )
        assertEquals(
            "A natively paired machine still dials with the shared identity",
            SHARED,
            bridge.openedManagedSockets.single { it.first == "env-native" }.second.localNoiseKeyB64,
        )
        val reconnect = client.reconnectActiveHost()
        assertTrue("Reconnect reports the missing key, got $reconnect", reconnect is CoreActionResult.Unavailable)
        val message = (reconnect as CoreActionResult.Unavailable).reason
        assertTrue("Message names the machine: $message", message.contains("Mac Studio"))
        assertFalse("Message carries no key reference: $message", message.contains("goat.pen.key"))
    }

    @Test
    fun migratedAndNativeMachinesEachPresentTheirOwnKeyOnDialReconnectAndSwitch() = runTest {
        val store = MapSecretStore()
        CutoverPairedMachineStore(store).savePairedMachines(
            listOf(
                record("env-studio", "Mac Studio", 'a', KEY_REF_A),
                record("env-native", "Native Mac", 'b', null),
            ),
        )
        store.entries[KEY_REF_A] = PRIV_A
        store.entries[SHARED_KEY] = SHARED
        val bridge = FakeNativeClientBridge()
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            clockMs = { 1_766_112_510_000L },
        )
        runCurrent()

        // Startup dial: the migrated machine presents its migrated key, the native one the shared identity.
        fun keysFor(envId: String) = bridge.openedManagedSockets.filter { it.first == envId }.map { it.second.localNoiseKeyB64 }
        assertEquals(listOf(PRIV_A), keysFor("env-studio"))
        assertEquals(listOf(SHARED), keysFor("env-native"))

        // Manual reconnect of the active (migrated) machine dials with the migrated key again.
        assertEquals(CoreActionResult.Accepted, client.reconnectActiveHost())
        assertEquals(listOf(PRIV_A, PRIV_A), keysFor("env-studio"))

        // Switching to the offline native machine dials it with the shared identity.
        assertEquals(CoreActionResult.Accepted, client.switchActiveHost("env-native"))
        assertEquals(listOf(SHARED, SHARED), keysFor("env-native"))
        assertEquals(0, bridge.newIdentityCount)
    }

    @Test
    fun invalidPhoneKeyRefNeverFallsBackToTheSharedKey() = runTest {
        val store = MapSecretStore()
        store.entries[CutoverPairedMachineStore.KEY_PAIRED_HOSTS] =
            """[{"environmentId":"env-x","label":"Odd Mac","nodeId":"${"d".repeat(26)}",""" +
            """"remoteNoisePubB64":"serverNoisePubD","deviceId":"dev-x","relays":["$RELAY"],"direct":[],""" +
            """"phoneKeyRef":"goat.secret.cred.conn1"}]"""
        store.entries["goat.secret.cred.conn1"] = "notANoiseKey"
        store.entries[SHARED_KEY] = SHARED
        val bridge = FakeNativeClientBridge()

        LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            clockMs = { 1_766_112_510_000L },
        )
        runCurrent()

        assertTrue(
            "A machine with an invalid key reference is not dialed: ${bridge.openedManagedSockets}",
            bridge.openedManagedSockets.isEmpty(),
        )
    }

    @Test
    fun newPairingKeepsTheRestoredMachinesKeyReference() = runTest {
        val store = MapSecretStore()
        CutoverPairedMachineStore(store).savePairedMachines(listOf(record("env-studio", "Mac Studio", 'a', KEY_REF_A)))
        store.entries[KEY_REF_A] = PRIV_A
        store.entries[SHARED_KEY] = SHARED
        val bridge = FakeNativeClientBridge()
        bridge.pairPollResponses.add(
            PenPairingHttpResponse(200, """{"deviceId":"dev-new","environmentId":"env-new","label":"New Mac"}"""),
        )
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            clockMs = { 1_766_112_510_000L },
        )
        runCurrent()

        val outcome = client.pairingHost.runPenPairing(PenPairingRequest.Payload(buildPenQrV2Link(seed = 7))) {}
        runCurrent()
        assertTrue("Pairing succeeds, got $outcome", outcome is PenPairingOutcome.Finished && outcome.view is PenPairingView.Paired)

        val persisted = JSONArray(store.entries.getValue(CutoverPairedMachineStore.KEY_PAIRED_HOSTS))
        val byEnv = (0 until persisted.length()).associate { i ->
            val o = persisted.getJSONObject(i)
            o.getString("environmentId") to o.optString("phoneKeyRef", "").ifEmpty { null }
        }
        assertEquals(KEY_REF_A, byEnv["env-studio"])
        assertTrue("New machine is persisted", byEnv.containsKey("env-new"))
        assertNull("A native pairing uses the shared identity and stores no key reference", byEnv["env-new"])
        assertEquals(
            "The restore store still reads the reference back",
            KEY_REF_A,
            CutoverPairedMachineStore(store).loadPairedMachines().single { it.environmentId == "env-studio" }.phoneKeyRef,
        )
        assertEquals(
            "The new machine dials with the shared identity",
            SHARED,
            bridge.openedManagedSockets.last { it.first == "env-new" }.second.localNoiseKeyB64,
        )
    }

    @Test
    fun presentButBlankOrNonStringPhoneKeyRefFailsClosedAndSurvivesARewrite() = runTest {
        val store = MapSecretStore()
        fun host(env: String, node: Char, refJson: String) =
            """{"environmentId":"$env","label":"$env","nodeId":"${node.toString().repeat(26)}",""" +
                """"remoteNoisePubB64":"serverNoisePub$node","deviceId":"dev-$env","relays":["$RELAY"],"direct":[],""" +
                """"phoneKeyRef":$refJson}"""
        store.entries[CutoverPairedMachineStore.KEY_PAIRED_HOSTS] =
            "[" + listOf(host("env-blank", 'd', "\"  \""), host("env-number", 'e', "5"), host("env-null", 'f', "null")).joinToString(",") + "]"
        store.entries[SHARED_KEY] = SHARED
        val bridge = FakeNativeClientBridge()
        bridge.pairPollResponses.add(
            PenPairingHttpResponse(200, """{"deviceId":"dev-new","environmentId":"env-new","label":"New Mac"}"""),
        )
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            clockMs = { 1_766_112_510_000L },
        )
        runCurrent()
        assertTrue(
            "A present but unusable key reference never dials with the shared key: ${bridge.openedManagedSockets}",
            bridge.openedManagedSockets.isEmpty(),
        )

        // A native pairing rewrites the list; the unusable references must stay unusable.
        val outcome = client.pairingHost.runPenPairing(PenPairingRequest.Payload(buildPenQrV2Link(seed = 9))) {}
        runCurrent()
        assertTrue("Pairing succeeds, got $outcome", outcome is PenPairingOutcome.Finished && outcome.view is PenPairingView.Paired)
        val rewritten = FakeNativeClientBridge()
        LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = rewritten,
            secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            clockMs = { 1_766_112_510_000L },
        )
        runCurrent()
        assertEquals(
            "After the rewrite only the natively paired machine dials",
            listOf("env-new" to SHARED),
            rewritten.openedManagedSockets.map { it.first to it.second.localNoiseKeyB64 },
        )
    }

    @Test
    fun switchingToAnAlreadyConnectedMachineMovesTheHeaderToIt() = runTest {
        val store = MapSecretStore()
        CutoverPairedMachineStore(store).savePairedMachines(
            listOf(record("env-alpha", "Alpha Mac", 'a', null), record("env-beta", "Beta Mac", 'b', null)),
        )
        store.entries[SHARED_KEY] = SHARED
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { true to "{}" }
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            clockMs = { 1_766_112_510_000L },
        )
        runCurrent()
        bridge.openedManagedSockets.forEachIndexed { index, (envId, req) ->
            bridge.emitChange(
                NativeClientChange(
                    kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                    environmentId = envId,
                    socketId = req.socketId,
                    connected = true,
                    attachmentEpoch = 1L,
                    revision = index + 1L,
                ),
            )
        }
        runCurrent()
        assertEquals("Alpha Mac", (client.workspace.value.connectionState as CoreConnectionState.Connected).environmentName)

        assertEquals(CoreActionResult.Accepted, client.switchActiveHost("env-beta"))
        runCurrent()
        val state = client.workspace.value.connectionState
        assertTrue("Header shows the connected target, got $state", state is CoreConnectionState.Connected)
        assertEquals("env-beta", (state as CoreConnectionState.Connected).environmentId)
        assertEquals("Beta Mac", client.workspace.value.activeEnvironmentName)
    }

    @Test
    fun missingMigratedKeyIsShownOnStartupAndSwitchAndStopsAutomaticRetries() = runTest {
        val store = MapSecretStore()
        CutoverPairedMachineStore(store).savePairedMachines(
            listOf(record("env-studio", "Mac Studio", 'a', KEY_REF_A), record("env-native", "Native Mac", 'b', null)),
        )
        store.entries[SHARED_KEY] = SHARED
        val bridge = FakeNativeClientBridge()
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            clockMs = { 1_766_112_510_000L },
        )
        runCurrent()

        val state = client.workspace.value.connectionState
        assertTrue("Startup shows that the active machine needs pairing again, got $state", state is CoreConnectionState.AuthExpired)
        assertTrue((state as CoreConnectionState.AuthExpired).message.contains("Mac Studio"))
        assertTrue(client.workspace.value.hosts.single { it.id == "env-studio" }.authExpired)

        client.onNetworkAvailable()
        advanceTimeBy(120_000L)
        runCurrent()
        assertFalse("No automatic retry for a missing key", client.hasPendingReconnectTimer("env-studio"))
        assertFalse(bridge.openedManagedSockets.any { it.first == "env-studio" })

        assertEquals(CoreActionResult.Accepted, client.switchActiveHost("env-native"))
        val back = client.switchActiveHost("env-studio")
        assertTrue("Switching back reports the missing key, got $back", back is CoreActionResult.Unavailable)
        assertTrue((back as CoreActionResult.Unavailable).reason.contains("Mac Studio"))
        assertTrue(client.workspace.value.connectionState is CoreConnectionState.AuthExpired)
    }

    @Test
    fun nativeRePairingClearsTheMissingKeyMarkSoAFailedFirstDialRetries() = runTest {
        val store = MapSecretStore()
        CutoverPairedMachineStore(store).savePairedMachines(listOf(record("env-studio", "Mac Studio", 'a', KEY_REF_A)))
        store.entries[SHARED_KEY] = SHARED
        val bridge = FakeNativeClientBridge()
        bridge.pairPollResponses.add(
            PenPairingHttpResponse(200, """{"deviceId":"dev-re","environmentId":"env-studio","label":"Mac Studio"}"""),
        )
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            clockMs = { 1_766_112_510_000L },
        )
        runCurrent()
        assertTrue(client.workspace.value.connectionState is CoreConnectionState.AuthExpired)

        // The first dial after the native re-pairing fails (host briefly unreachable).
        bridge.openManagedSocketError = IllegalStateException("dial failed")
        client.pairingHost.runPenPairing(PenPairingRequest.Payload(buildPenQrV2Link(seed = 11))) {}
        runCurrent()
        assertEquals(
            "The re-paired machine dialed with the shared identity",
            SHARED,
            bridge.openedManagedSockets.last { it.first == "env-studio" }.second.localNoiseKeyB64,
        )
        assertTrue("A failed first dial schedules an automatic retry", client.hasPendingReconnectTimer("env-studio"))
        // Stop the retry loop: every retry would fail again and keep the test scheduler busy forever.
        client.disconnectHost("env-studio")
        assertFalse(client.hasPendingReconnectTimer("env-studio"))
    }

    @Test
    fun corruptMigratedKeyFailsClosedLikeAMissingOneWithoutLeakingIt() = runTest {
        val store = MapSecretStore()
        CutoverPairedMachineStore(store).savePairedMachines(listOf(record("env-studio", "Mac Studio", 'a', KEY_REF_A)))
        store.entries[KEY_REF_A] = "corruptKeyMaterial"
        store.entries[SHARED_KEY] = SHARED
        val bridge = FakeNativeClientBridge()
        bridge.identityFromNoiseKeyError = IllegalArgumentException("bad key corruptKeyMaterial")
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            clockMs = { 1_766_112_510_000L },
        )
        runCurrent()

        assertTrue(bridge.openedManagedSockets.isEmpty())
        val state = client.workspace.value.connectionState
        assertTrue("A corrupt key shows the machine needs pairing again, got $state", state is CoreConnectionState.AuthExpired)
        val message = (state as CoreConnectionState.AuthExpired).message
        assertTrue(message.contains("Mac Studio"))
        assertFalse("The message never carries key material: $message", message.contains("corruptKeyMaterial"))
        assertFalse(client.hasPendingReconnectTimer("env-studio"))
    }

    @Test
    fun savedActiveMachineIsRestoredAndDialedFirstAndSwitchesAreSaved() = runTest {
        val store = MapSecretStore()
        CutoverPairedMachineStore(store).savePairedMachines(
            listOf(record("env-alpha", "Alpha Mac", 'a', null), record("env-beta", "Beta Mac", 'b', null)),
        )
        CutoverPairedMachineStore(store).saveActiveMachineId("env-beta")
        store.entries[SHARED_KEY] = SHARED
        val bridge = FakeNativeClientBridge()
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            clockMs = { 1_766_112_510_000L },
        )
        runCurrent()

        assertEquals("The saved machine (RN hub after cutover) is dialed first", "env-beta", bridge.openedManagedSockets.first().first)
        assertEquals("Beta Mac", client.workspace.value.activeEnvironmentName)
        assertTrue(client.workspace.value.hosts.single { it.id == "env-beta" }.isActive)

        client.switchActiveHost("env-alpha")
        assertEquals("A switch is saved", "env-alpha", CutoverPairedMachineStore(store).loadActiveMachineId())
    }

    @Test
    fun aSavedActiveIdThatMatchesNoMachineFallsBackToTheFirst() = runTest {
        val store = MapSecretStore()
        CutoverPairedMachineStore(store).savePairedMachines(
            listOf(record("env-alpha", "Alpha Mac", 'a', null), record("env-beta", "Beta Mac", 'b', null)),
        )
        CutoverPairedMachineStore(store).saveActiveMachineId("env-gone")
        store.entries[SHARED_KEY] = SHARED
        val bridge = FakeNativeClientBridge()
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            clockMs = { 1_766_112_510_000L },
        )
        runCurrent()
        assertEquals("env-alpha", bridge.openedManagedSockets.first().first)
        assertEquals("Alpha Mac", client.workspace.value.activeEnvironmentName)
    }

    @Test
    fun cancelActivePenPairingSendsHostCancelBeforePairClose() = runTest {
        val store = MapSecretStore()
        val callOrder = mutableListOf<String>()
        val pollEntered = java.util.concurrent.CountDownLatch(1)
        val pollRelease = java.util.concurrent.CountDownLatch(1)
        val bridge = FakeNativeClientBridge()
        bridge.pairRequestInterceptor = { _, method, path ->
            if (method == "POST" && path == "/api/pen/pair/cancel") {
                synchronized(callOrder) { callOrder.add("cancel") }
                PenPairingHttpResponse(status = 204, body = "")
            } else if (method == "POST" && path == "/api/pen/pair") {
                synchronized(callOrder) { callOrder.add("pair") }
                PenPairingHttpResponse(status = 202, body = "")
            } else {
                synchronized(callOrder) { callOrder.add("poll") }
                pollEntered.countDown()
                pollRelease.await(5, java.util.concurrent.TimeUnit.SECONDS)
                PenPairingHttpResponse(status = 204, body = "")
            }
        }
        bridge.pairCloseListener = { _ ->
            synchronized(callOrder) { callOrder.add("close") }
        }
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = kotlinx.coroutines.Dispatchers.IO,
            clockMs = { 1_766_112_510_000L },
        )
        // On its own thread: the latch below blocks the test thread, so a job of the test scheduler would never start.
        val pairJob = async(kotlinx.coroutines.Dispatchers.IO) {
            client.pairingHost.runPenPairing(PenPairingRequest.Payload(buildPenQrV2Link(42))) {}
        }
        assertTrue("Pairing must reach GET /api/pen/pair/result", pollEntered.await(5, java.util.concurrent.TimeUnit.SECONDS))
        client.pairingHost.cancelPenPairing(discardPending = true)
        pollRelease.countDown()
        pairJob.await()
        val snapshot = synchronized(callOrder) { callOrder.toList() }
        assertTrue("Cancel must send POST /api/pen/pair/cancel (#6752): $snapshot", snapshot.contains("cancel"))
        assertTrue(
            "POST /api/pen/pair/cancel must precede pairClose (#6752): $snapshot",
            snapshot.indexOf("cancel") < snapshot.indexOf("close"),
        )
    }
}

private const val RELAY = "wss://158-180-76-7.sslip.io"

internal fun buildPenQrV2Link(
    seed: Int = 1,
    scheme: String = "goat2-dev",
    relay: String = RELAY,
    directIpv4: ByteArray = byteArrayOf(100, 64, 1, seed.toByte()),
    directPort: Int = 47021,
    expiresAtSeconds: Long = 1_766_112_510L + 600L,
): String {
    val bytes = ByteArrayOutputStream()
    DataOutputStream(bytes).use { out ->
        out.writeByte(2)
        out.write(ByteArray(16) { (seed + it).toByte() })
        out.write(ByteArray(32) { (seed + 16 + it).toByte() })
        out.write(ByteArray(32) { (seed + 48 + it).toByte() })
        out.writeInt(expiresAtSeconds.toInt())
        val relayBytes = relay.toByteArray(StandardCharsets.US_ASCII)
        out.writeByte(1)
        out.writeByte(relayBytes.size)
        out.write(relayBytes)
        out.writeByte(1)
        out.writeByte(4)
        out.write(directIpv4)
        out.writeShort(directPort)
    }
    return "$scheme://pair?pen=${PairingLinkParser.encodeBase64Url(bytes.toByteArray())}"
}
