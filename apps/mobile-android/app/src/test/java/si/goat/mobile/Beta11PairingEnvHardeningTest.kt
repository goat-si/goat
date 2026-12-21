package si.goat.mobile

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import java.io.ByteArrayOutputStream
import java.io.File
import java.nio.charset.StandardCharsets
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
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
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.DirectCoreUtilityUniFfi
import si.goat.mobile.core.ffi.PenPairingHttpResponse
import si.goat.mobile.core.ffi.Wave2DirectCorePlatformUniFfi
import si.goat.mobile.core.media.MediaHostCalls
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PairingLinkParser
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.bots.BotCreationProfile
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.features.liveview.devicepreview.DeviceHardwareButton
import si.goat.mobile.features.liveview.devicepreview.DeviceInput
import si.goat.mobile.features.liveview.devicepreview.DeviceOrientation
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewKey
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewViewModel
import si.goat.mobile.features.liveview.devicepreview.DeviceTouchPhase
import si.goat.mobile.features.liveview.overlay.Wave11FText
import si.goat.mobile.features.liveview.overlay.liveWave11FServices
import si.goat.mobile.features.media.studio.FleetRoutedMediaHostCalls
import si.goat.mobile.features.media.studio.extractFleetRoutedFields
import si.goat.mobile.features.pairing.pairing.ConnectionPhase
import si.goat.mobile.features.pairing.pairing.HubConnectResult
import si.goat.mobile.features.pairing.pairing.PairingHost
import si.goat.mobile.features.pairing.pairing.PullRequestRouting
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.UnconfiguredSettingsSuiteService
import si.goat.mobile.features.settings.machines.EnvironmentDetailData
import si.goat.mobile.features.settings.machines.EnvironmentDirectAddress
import si.goat.mobile.features.settings.machines.EnvironmentDirectConnectionState
import si.goat.mobile.features.settings.machines.SettingsEnvironmentDetailViewModel

/**
 * Beta 11 red-first hardening tests covering:
 * 1. LivePairingHost wiring for all 5 previously omitted methods (`connectHub`, `hubDependentsNotice`,
 *    `setEnvironmentEnabled`, `updateEnvironment`, `setPullRequestRouting`).
 * 2. SettingsEnvironmentDetailViewModel backed by real SettingsSuiteService RPCs/persistence with
 *    zero fake local-only edits or fake direct-probe success.
 * 3. LiveDevicePreviewSource non-crashing Simulator/Emulator handling + raw-to-scoped threadId match.
 * 4. Reflection ratchet reduction (`android-prod-reflection` 11 -> <= 7) + dual-mode direct adapters.
 * 5. GoatBotRosterClient live override audit (zero accidental fallthrough to UnsupportedOperationException).
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta11PairingEnvHardeningTest {

    private class InMemorySecretStore : SecureSecretStore {
        private val map = ConcurrentHashMap<String, String>()
        override fun getString(key: String): String? = map[key]
        override fun putString(key: String, value: String): Boolean {
            map[key] = value
            return true
        }
        override fun remove(key: String): Boolean = map.remove(key) != null
        override fun contains(key: String): Boolean = map.containsKey(key)
    }

    private val mainDispatcher = StandardTestDispatcher()

    @Before
    fun setUp() {
        Dispatchers.setMain(mainDispatcher)
    }

    @After
    fun tearDown() {
        Dispatchers.resetMain()
    }

    private fun locateAppSrcDir(): File {
        val candidates = listOf(
            File("src"),
            File("app/src"),
            File("apps/mobile-android/app/src"),
        )
        return candidates.firstOrNull { File(it, "main/java/si/goat/mobile").isDirectory }
            ?: error("Could not locate apps/mobile-android/app/src from ${File(".").absolutePath}")
    }

    private fun mainFile(relativeUnderMobile: String): File =
        File(locateAppSrcDir(), "main/java/si/goat/mobile/$relativeUnderMobile")

    private fun stripCommentsAndStrings(src: String): String {
        val out = StringBuilder(src.length)
        var i = 0
        val n = src.length
        while (i < n) {
            val c = src[i]
            val next = if (i + 1 < n) src[i + 1] else '\u0000'
            when {
                c == '/' && next == '/' -> {
                    i += 2
                    while (i < n && src[i] != '\n') i++
                }
                c == '/' && next == '*' -> {
                    i += 2
                    var depth = 1
                    while (i < n && depth > 0) {
                        if (src[i] == '/' && i + 1 < n && src[i + 1] == '*') {
                            depth++
                            i += 2
                        } else if (src[i] == '*' && i + 1 < n && src[i + 1] == '/') {
                            depth--
                            i += 2
                        } else {
                            if (src[i] == '\n') out.append('\n')
                            i++
                        }
                    }
                }
                c == '"' && i + 2 < n && src[i + 1] == '"' && src[i + 2] == '"' -> {
                    i += 3
                    while (i < n) {
                        if (src[i] == '"' && i + 2 < n && src[i + 1] == '"' && src[i + 2] == '"') {
                            i += 3
                            break
                        }
                        if (src[i] == '\n') out.append('\n')
                        i++
                    }
                    out.append("\"\"")
                }
                c == '"' -> {
                    i++
                    while (i < n && src[i] != '\n') {
                        if (src[i] == '\\') {
                            i += 2
                            continue
                        }
                        if (src[i] == '"') {
                            i++
                            break
                        }
                        i++
                    }
                    out.append("\"\"")
                }
                else -> {
                    out.append(c)
                    i++
                }
            }
        }
        return out.toString()
    }

    private fun seedPairedHosts(
        store: InMemorySecretStore,
        hosts: List<JSONObject>,
    ) {
        val arr = JSONArray()
        hosts.forEach { arr.put(it) }
        store.putString(LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS, arr.toString())
    }

    private fun buildSamplePenQrV2Link(relay: String = PenChannel.DEFAULT_RELEASE_RELAYS.first()): String {
        val out = ByteArrayOutputStream()
        out.write(2)
        out.write(ByteArray(16) { 0x41 })
        out.write(ByteArray(32) { 0x42 })
        out.write(ByteArray(32) { 0x43 })
        val expiresAt = (System.currentTimeMillis() / 1000L) + 600L
        out.write(((expiresAt ushr 24) and 0xFF).toInt())
        out.write(((expiresAt ushr 16) and 0xFF).toInt())
        out.write(((expiresAt ushr 8) and 0xFF).toInt())
        out.write((expiresAt and 0xFF).toInt())
        val relayBytes = relay.toByteArray(StandardCharsets.US_ASCII)
        out.write(1)
        out.write(relayBytes.size)
        out.write(relayBytes)
        out.write(1)
        out.write(4)
        out.write(byteArrayOf(100, 64, 1, 9))
        out.write((47021 ushr 8) and 0xFF)
        out.write(47021 and 0xFF)
        return "goat2://pair?pen=${PairingLinkParser.encodeBase64Url(out.toByteArray())}"
    }

    // ---- 1A. LivePairingHost: wire all 5 previously omitted methods ----

    @Test
    fun livePairingHost_allFivePreviouslyOmittedMethodsAreWiredEndToEnd() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val context = ApplicationProvider.getApplicationContext<Context>()
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedPairedHosts(
            store,
            listOf(
                JSONObject()
                    .put("environmentId", "env-hub-1")
                    .put("label", "Mac Studio")
                    .put("nodeId", "node-hub-1")
                    .put("remoteNoisePubB64", "pub-hub-1")
                    .put("deviceId", "dev-1")
                    .put("relays", JSONArray().put("wss://relay.example"))
                    .put("direct", JSONArray()),
            ),
        )
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            alertContext = context,
        )
        runCurrent()
        val socketId = bridge.openedManagedSockets.last().second.socketId
        bridge.emitInboundFrame("env-hub-1", socketId, """{"type":"phone_hello","environmentId":"env-hub-1","label":"Mac Studio"}""")
        runCurrent()

        val pairingHost = client.pairingHost

        // 1. connectHub: direct HTTP URL must return honest Unsupported (never NOT_ATTACHED)
        val directResult = pairingHost.connectHub("https://studio.ts.net/#token=abc", routeFor = null, preferRoute = false)
        assertTrue("Direct URL connectHub must return Unsupported, got $directResult", directResult is HubConnectResult.Unsupported)
        assertFalse(
            "connectHub must never return NOT_ATTACHED",
            (directResult as HubConnectResult.Unsupported).message.contains(PairingHost.NOT_ATTACHED),
        )

        // 1b. connectHub: valid Pen QR payload completes pairing and returns Connected(envId)
        bridge.pairPollResponses.addLast(
            PenPairingHttpResponse(
                status = 200,
                body = """{"deviceId":"dev-new","environmentId":"env-new-2","label":"Mac Mini"}""",
            ),
        )
        val qrLink = buildSamplePenQrV2Link()
        val connectedResult = pairingHost.connectHub(qrLink, routeFor = null, preferRoute = false)
        assertEquals(HubConnectResult.Connected("env-new-2"), connectedResult)

        // 2. hubDependentsNotice: detects fleet peers reachable ONLY through the hub being removed
        assertNull(pairingHost.hubDependentsNotice("env-hub-1", "Mac Studio"))
        bridge.emitInboundFrame(
            "env-hub-1",
            socketId,
            """{"type":"fleet_summary","machines":[
                {"nodeId":"node-hub-1","name":"Mac Studio","isLocal":true,"online":true},
                {"nodeId":"peer-gpu-1","name":"GPU Rig","isLocal":false,"online":true},
                {"nodeId":"peer-linux-2","name":"Linux Box","isLocal":false,"online":true}
            ]}""",
        )
        runCurrent()
        val notice = pairingHost.hubDependentsNotice("env-hub-1", "Mac Studio")
        assertNotNull("Expected hubDependentsNotice for fleet peers reached only through Mac Studio", notice)
        assertTrue("Notice must list dependent peers: $notice", notice!!.contains("GPU Rig") && notice.contains("Linux Box"))
        assertTrue("Notice must name hub label: $notice", notice.contains("Mac Studio"))

        // 3. setEnvironmentEnabled: disables + disconnects and re-enables + reconnects
        val disableRes = pairingHost.setEnvironmentEnabled("env-hub-1", false)
        assertEquals(CoreActionResult.Accepted, disableRes)
        runCurrent()
        val afterDisable = pairingHost.connections.value.environments.first { it.environmentId == "env-hub-1" }
        assertFalse("Disabled environment must project isEnabled=false", afterDisable.isEnabled)
        assertEquals(ConnectionPhase.OFFLINE, afterDisable.phase)

        val enableRes = pairingHost.setEnvironmentEnabled("env-hub-1", true)
        assertEquals(CoreActionResult.Accepted, enableRes)
        runCurrent()
        val afterEnable = pairingHost.connections.value.environments.first { it.environmentId == "env-hub-1" }
        assertTrue("Re-enabled environment must project isEnabled=true", afterEnable.isEnabled)

        // 4. updateEnvironment: persists label and direct address cleanly & enforces allowlist/URL validation
        assertTrue(
            "Unlisted relay URL must be rejected",
            pairingHost.updateEnvironment("env-hub-1", "Studio Pro", "wss://attacker.example") is CoreActionResult.Rejected,
        )
        assertTrue(
            "Empty scheme URL must be rejected",
            pairingHost.updateEnvironment("env-hub-1", "Studio Pro", "https://") is CoreActionResult.Rejected,
        )
        assertTrue(
            "Arbitrary scheme must be rejected",
            pairingHost.updateEnvironment("env-hub-1", "Studio Pro", "javascript:alert(1)") is CoreActionResult.Rejected,
        )
        assertTrue(
            "Userinfo URL must be rejected",
            pairingHost.updateEnvironment("env-hub-1", "Studio Pro", "https://user:pass@host.example") is CoreActionResult.Rejected,
        )
        val updateRes = pairingHost.updateEnvironment("env-hub-1", "Studio Pro", "100.64.2.8:47021")
        assertEquals(CoreActionResult.Accepted, updateRes)
        runCurrent()
        val afterUpdate = pairingHost.connections.value.environments.first { it.environmentId == "env-hub-1" }
        assertEquals("Studio Pro", afterUpdate.label)
        assertEquals("100.64.2.8:47021", afterUpdate.displayUrl)
        val persistedJson = store.getString(LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS).orEmpty()
        assertTrue("Updated label must persist to SecureSecretStore", persistedJson.contains("Studio Pro"))
        assertTrue("Updated direct address must persist to SecureSecretStore", persistedJson.contains("100.64.2.8:47021"))
        assertTrue("Updated direct address must be recorded in manualDirect", persistedJson.contains("manualDirect"))

        // 5. setPullRequestRouting: persists per-environment PR routing and projects immediately
        val prRes = pairingHost.setPullRequestRouting("env-hub-1", PullRequestRouting.READ_WRITE)
        assertEquals(CoreActionResult.Accepted, prRes)
        runCurrent()
        val afterPr = pairingHost.connections.value.environments.first { it.environmentId == "env-hub-1" }
        assertEquals(PullRequestRouting.READ_WRITE, afterPr.pullRequestRouting)
        val unknownPr = pairingHost.setPullRequestRouting("env-unknown", PullRequestRouting.READ)
        assertTrue("Unknown environment PR routing must reject", unknownPr is CoreActionResult.Rejected)

        // P1 #1 regression: disabled host stays disabled across fresh restart, foreground, network, and recoverPenIdentities
        val disabledStore = InMemorySecretStore()
        seedPairedHosts(
            disabledStore,
            listOf(
                JSONObject()
                    .put("environmentId", "env-disabled")
                    .put("label", "Disabled Mac")
                    .put("nodeId", "node-disabled")
                    .put("remoteNoisePubB64", "pub-disabled")
                    .put("deviceId", "dev-disabled")
                    .put("relays", JSONArray().put("wss://relay.example"))
                    .put("direct", JSONArray())
                    .put("isEnabled", false),
            ),
        )
        val restartBridge = FakeNativeClientBridge()
        val restartedClient = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = restartBridge,
            secretStore = disabledStore,
            ioDispatcher = dispatcher,
            alertContext = context,
        )
        runCurrent()
        assertTrue("Disabled host must NOT dial on startup", restartBridge.openedManagedSockets.isEmpty())
        restartedClient.didBecomeActive()
        restartedClient.onNetworkAvailable()
        restartedClient.pairingHost.recoverPenIdentities()
        runCurrent()
        assertTrue(
            "Disabled host must NOT dial on foreground resume, network recovery, or recoverPenIdentities",
            restartBridge.openedManagedSockets.isEmpty(),
        )
    }

    // ---- 1B. SettingsEnvironmentDetailViewModel: real service RPCs & zero fake success ----

    @Test
    fun settingsEnvDetailViewModel_neverFakesLocalEditsOrDirectProbeWhenServiceFails() = runTest(mainDispatcher) {
        val loadedDetail = EnvironmentDetailData(
            environmentId = "env-1",
            label = "Mac Studio",
            displayUrl = "wss://relay.example",
            connected = true,
            enabled = true,
            directConnection = EnvironmentDirectConnectionState(
                activePath = "Relay",
                causeCode = "mdns_not_found",
                savedAddresses = listOf(EnvironmentDirectAddress("100.64.1.1:47021", "Tailnet", addedOnPhone = true)),
            ),
        )
        val failingService = object : SettingsSuiteService by UnconfiguredSettingsSuiteService() {
            override suspend fun loadEnvironmentDetail(environmentId: String): M4CResult<EnvironmentDetailData?> =
                M4CResult.Success(loadedDetail)
        }

        val vm = SettingsEnvironmentDetailViewModel("env-1", failingService)
        vm.load()
        advanceUntilIdle()
        assertEquals("Mac Studio", vm.uiState.value.detail?.label)

        // updateConnectionDetails must NOT fake local save when service fails
        vm.updateConnectionDetails("Fake Local Label", "192.168.1.99:47021")
        advanceUntilIdle()
        assertEquals("Label must remain unchanged on service failure", "Mac Studio", vm.uiState.value.detail?.label)
        assertNull("Notice must not claim saved on failure", vm.uiState.value.notice)
        assertNotNull("Explicit error must be surfaced on failure", vm.uiState.value.error)

        // tryDirectConnection must NOT fake "Direct connection verified." just because savedAddresses is non-empty
        vm.tryDirectConnection()
        advanceUntilIdle()
        assertEquals("Active path must stay Relay when probe fails", "Relay", vm.uiState.value.detail?.directConnection?.activePath)
        assertNull("Notice must not fake direct verification on failure", vm.uiState.value.notice)
        assertNotNull("Explicit error must be surfaced when direct probe fails", vm.uiState.value.error)

        // addDirectAddress must NOT mutate local state when service fails
        val validationErr = vm.addDirectAddress("100.64.9.9:47021")
        assertNull(validationErr)
        advanceUntilIdle()
        assertEquals(1, vm.uiState.value.detail?.directConnection?.savedAddresses?.size)
        assertNotNull("Explicit error must be surfaced when addDirectAddress fails", vm.uiState.value.error)

        // removeDirectAddress must NOT mutate local state when service fails
        vm.removeDirectAddress("100.64.1.1:47021")
        advanceUntilIdle()
        assertEquals(1, vm.uiState.value.detail?.directConnection?.savedAddresses?.size)
        assertNotNull("Explicit error must be surfaced when removeDirectAddress fails", vm.uiState.value.error)
    }

    @Test
    fun settingsEnvDetailViewModel_persistsEditsAndDirectAddressesThroughLiveSettingsSuite() = runTest(mainDispatcher) {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedPairedHosts(
            store,
            listOf(
                JSONObject()
                    .put("environmentId", "env-live-1")
                    .put("label", "Office Mac")
                    .put("nodeId", "node-live-1")
                    .put("remoteNoisePubB64", "pub-live-1")
                    .put("deviceId", "dev-live-1")
                    .put("relays", JSONArray().put("wss://relay.example"))
                    .put("direct", JSONArray()),
            ),
        )
        val liveClient = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = mainDispatcher,
            alertContext = context,
        )
        advanceUntilIdle()
        val socketId = bridge.openedManagedSockets.last().second.socketId
        bridge.emitInboundFrame("env-live-1", socketId, """{"type":"phone_hello","environmentId":"env-live-1","label":"Office Mac"}""")
        advanceUntilIdle()

        val vm = SettingsEnvironmentDetailViewModel("env-live-1", liveClient.settingsSuite)
        vm.load()
        advanceUntilIdle()
        assertEquals("Office Mac", vm.uiState.value.detail?.label)

        // Add direct address -> persisted in SecureSecretStore and survives reload
        assertNull(vm.addDirectAddress("studio.ts.net:47022"))
        advanceUntilIdle()
        assertEquals(
            listOf("studio.ts.net:47022"),
            vm.uiState.value.detail?.directConnection?.savedAddresses?.map { it.address },
        )

        // Reload fresh ViewModel and confirm persisted address is returned
        val vmReloaded = SettingsEnvironmentDetailViewModel("env-live-1", liveClient.settingsSuite)
        vmReloaded.load()
        advanceUntilIdle()
        assertEquals(
            listOf("studio.ts.net:47022"),
            vmReloaded.uiState.value.detail?.directConnection?.savedAddresses?.map { it.address },
        )

        // Remove direct address -> removed from persistence
        vmReloaded.removeDirectAddress("studio.ts.net:47022")
        advanceUntilIdle()
        assertTrue(vmReloaded.uiState.value.detail?.directConnection?.savedAddresses.orEmpty().isEmpty())

        // Update connection details -> persisted cleanly (and manualDirect marks addedOnPhone=true)
        vmReloaded.updateConnectionDetails("Home Studio", "100.64.5.5:47021")
        advanceUntilIdle()
        assertEquals("Home Studio", vmReloaded.uiState.value.detail?.label)
        assertEquals("100.64.5.5:47021", vmReloaded.uiState.value.detail?.displayUrl)
        assertTrue(
            "Direct address added via updateConnectionDetails must be removable (addedOnPhone=true)",
            vmReloaded.uiState.value.detail?.directConnection?.savedAddresses?.any {
                it.address == "100.64.5.5:47021" && it.addedOnPhone
            } == true,
        )

        // Probe direct connection -> calls real reconnectHost AND does NOT fake "Direct" without observed PenPathKind.DIRECT
        val dialCountBefore = bridge.openedManagedSockets.size
        vmReloaded.tryDirectConnection()
        advanceUntilIdle()
        assertTrue(
            "tryDirectConnection must invoke real reconnect dial",
            bridge.openedManagedSockets.size > dialCountBefore,
        )
        assertEquals(
            "Must stay Relay until Rust PenSocketListener actually opens a DIRECT path",
            "Relay",
            vmReloaded.uiState.value.detail?.directConnection?.activePath,
        )
        assertFalse(
            "Must NOT fake 'Direct connection verified.' before PenPathKind.DIRECT is observed",
            vmReloaded.uiState.value.notice.orEmpty().contains("verified", ignoreCase = true),
        )

        // Once Rust reports PenPathKind.DIRECT on the active socket, load() reflects Direct honestly
        val latestSocketId = bridge.openedManagedSockets.last().second.socketId
        bridge.emitInboundFrame("env-live-1", latestSocketId, """{"type":"phone_hello","environmentId":"env-live-1","label":"Home Studio"}""")
        bridge.emitSocketOpenPath("env-live-1", latestSocketId, "DIRECT")
        advanceUntilIdle()
        vmReloaded.load()
        advanceUntilIdle()
        assertEquals("Direct", vmReloaded.uiState.value.detail?.directConnection?.activePath)
        assertNull(vmReloaded.uiState.value.detail?.directConnection?.causeCode)
    }

    // ---- 1C. LiveDevicePreviewSource: Simulator/Emulator non-crashing & scoped threadId ----

    @Test
    fun liveDevicePreviewSource_handlesSimulatorAndEmulatorWithoutThrowingAndNormalizesThreadId() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val context = ApplicationProvider.getApplicationContext<Context>()
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedPairedHosts(
            store,
            listOf(
                JSONObject()
                    .put("environmentId", "env-1")
                    .put("label", "MacBook Pro")
                    .put("nodeId", "node-1")
                    .put("remoteNoisePubB64", "pub-1")
                    .put("deviceId", "dev-1")
                    .put("relays", JSONArray().put("wss://relay.example"))
                    .put("direct", JSONArray()),
            ),
        )
        // Minimal valid 24-byte PNG header with 390x844 dimensions
        val pngBytes = byteArrayOf(
            0x89.toByte(), 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A,
            0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
            0x00, 0x00, 0x01, 0x86.toByte(), // width = 390
            0x00, 0x00, 0x03, 0x4C, // height = 844
        )
        val b64Png = android.util.Base64.encodeToString(pngBytes, android.util.Base64.NO_WRAP)
        val penCalls = mutableListOf<Triple<String, String, String>>()
        val live = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            alertContext = context,
            penHttpExecutor = { req, _ ->
                val method = req.optString("method", "GET")
                val path = req.optString("path", "")
                val body = req.optString("body", "")
                val sink = req.optString("sinkPath", "")
                penCalls.add(Triple(method, path, body))
                when {
                    path == "/api/device/state" || path == "/api/device/list" -> {
                        val stateJson = """{"hosts":[{"id":"local","label":"MacBook Pro"}],
                            "devices":[
                                {"hostId":"local","id":"sim-iphone-17","platform":"ios","name":"iPhone 17","physical":false},
                                {"hostId":"local","id":"emulator-5554","platform":"android","name":"Pixel 9","physical":false},
                                {"hostId":"local","id":"00008140-REAL","platform":"ios","name":"Jun iPhone","physical":true}
                            ],
                            "sessions":[
                                {"threadId":"t-1","hostId":"local","deviceId":"sim-iphone-17","platform":"ios"},
                                {"threadId":"t-1","hostId":"local","deviceId":"emulator-5554","platform":"android"},
                                {"threadId":"t-1","hostId":"local","deviceId":"00008140-REAL","platform":"ios"}
                            ]}"""
                        if (sink.isNotBlank()) File(sink).writeText(stateJson)
                        JSONObject().put("status", 200).put("body", stateJson)
                    }
                    path.contains("screenshot") -> {
                        if (sink.isNotBlank()) File(sink).writeBytes(pngBytes)
                        JSONObject()
                            .put("status", 200)
                            .put("contentType", "image/png")
                            .put("bodyBase64", b64Png)
                    }
                    path == "/api/device/action" || path.endsWith("/act") -> JSONObject()
                        .put("status", 200)
                        .put("body", """{"ok":true}""")
                    else -> JSONObject().put("status", 404).put("body", "{}")
                }
            },
        )
        runCurrent()
        val socketId = bridge.openedManagedSockets.last().second.socketId
        bridge.emitInboundFrame("env-1", socketId, """{"type":"phone_hello","environmentId":"env-1","label":"MacBook Pro"}""")
        runCurrent()

        val deviceSource = liveWave11FServices(live).devicePreviewSource!!
        val vm = DevicePreviewViewModel(client = deviceSource.client, threadId = "env-1::t-1")
        val handle = deviceSource.connect("env-1::t-1", vm)
        try {
            runCurrent()
            // Raw threadId "t-1" from /api/device/state MUST match host-scoped "env-1::t-1"
            assertEquals("All 3 devices (sim, emu, real) must match scoped thread", 3, vm.uiState.value.previews.size)
            assertEquals(390, vm.uiState.value.frameWidth)
            assertEquals(844, vm.uiState.value.frameHeight)
            assertEquals("screenWidth must be synced from decoded preview dimensions", 390, vm.uiState.value.screenWidth)
            assertEquals("screenHeight must be synced from decoded preview dimensions", 844, vm.uiState.value.screenHeight)

            // Simulator tap/touch/button must NOT crash/throw UnsupportedOperationException and must NOT POST invalid /api/device/action
            val simKey = DevicePreviewKey("local", "sim-iphone-17")
            val postsBefore = penCalls.count { it.first == "POST" }
            deviceSource.client.sendInput(simKey, DeviceInput.Tap(0.5, 0.5))
            deviceSource.client.sendInput(simKey, DeviceInput.Touch(DeviceTouchPhase.BEGIN, 0.4, 0.4))
            deviceSource.client.sendInput(simKey, DeviceInput.Button(DeviceHardwareButton.HOME))
            assertEquals("No invalid POSTs may be sent for simulator tap/touch/home", postsBefore, penCalls.count { it.first == "POST" })
            assertTrue(
                "ViewModel must surface clear honest notice for simulator unsupported touch input",
                (vm.uiState.value.errorMessage as? Wave11FText.Raw)?.text?.contains("device-hub", ignoreCase = true) == true,
            )

            // Emulator back/tap must also NOT crash/throw
            val emuKey = DevicePreviewKey("local", "emulator-5554")
            deviceSource.client.sendInput(emuKey, DeviceInput.Button(DeviceHardwareButton.BACK))
            assertEquals(postsBefore, penCalls.count { it.first == "POST" })

            // ROTATE on simulator succeeds and updates VM orientation
            deviceSource.client.sendInput(simKey, DeviceInput.Button(DeviceHardwareButton.ROTATE))
            assertTrue(penCalls.any { it.second == "/api/device/action" })
            assertEquals(DeviceOrientation.LANDSCAPE_LEFT, vm.uiState.value.orientation)

            // Physical iOS tap still posts to /api/device/physical-ios/{udid}/act
            val realKey = DevicePreviewKey("local", "00008140-REAL")
            deviceSource.client.sendInput(realKey, DeviceInput.Tap(0.5, 0.5))
            assertTrue(penCalls.any { it.second == "/api/device/physical-ios/00008140-REAL/act" })

            // P2 #4 regression: retryHost and inspectDeviceTools must preserve host-scoped threadId
            deviceSource.client.retryHost("local")
            assertEquals("retryHost must keep all 3 previews matched to env-1::t-1", 3, vm.uiState.value.previews.size)
            deviceSource.client.inspectDeviceTools()
            assertEquals("inspectDeviceTools must keep all 3 previews matched to env-1::t-1", 3, vm.uiState.value.previews.size)
        } finally {
            handle.close()
        }
    }

    // ---- 2. Reflection ratchet reduction + direct dual-mode adapters ----

    @Test
    fun reflectionHardening_penSocketProxyAppAndMediaPlayerContainZeroReflection() {
        val reflectionPattern = Regex("""\bjava\s*\.\s*lang\s*\.\s*reflect\b|\bClass\s*(?:\.|::)\s*forName\b""")
        val zeroReflectionFiles = listOf(
            "core/ffi/UniFFIPenSocketProxy.kt",
            "app/GoatNativeApplication.kt",
            "features/media/studio/MediaVideoPlayer.kt",
        )
        for (rel in zeroReflectionFiles) {
            val code = stripCommentsAndStrings(mainFile(rel).readText())
            assertFalse(
                "$rel must contain ZERO java.lang.reflect / Class.forName references",
                reflectionPattern.containsMatchIn(code),
            )
        }
        val supportCode = stripCommentsAndStrings(mainFile("core/ffi/UniFFIReflectionSupport.kt").readText())
        assertFalse(
            "UniFFIReflectionSupport.kt must contain ZERO Class.forName references",
            Regex("""\bClass\s*(?:\.|::)\s*forName\b""").containsMatchIn(supportCode),
        )

        // Dual-mode DirectCoreUtilityUniFfi pair exists with zero reflection
        val appSrc = locateAppSrcDir()
        val directFile = File(appSrc, "uniffiDirect/java/si/goat/mobile/core/ffi/DirectCoreUtilityUniFfi.kt")
        val stubFile = File(appSrc, "uniffiStub/java/si/goat/mobile/core/ffi/DirectCoreUtilityUniFfi.kt")
        assertTrue("Missing uniffiDirect/DirectCoreUtilityUniFfi.kt", directFile.isFile)
        assertTrue("Missing uniffiStub/DirectCoreUtilityUniFfi.kt", stubFile.isFile)
        assertFalse(reflectionPattern.containsMatchIn(stripCommentsAndStrings(directFile.readText())))
        assertFalse(reflectionPattern.containsMatchIn(stripCommentsAndStrings(stubFile.readText())))
        assertEquals(Wave2DirectCorePlatformUniFfi.IS_DIRECT_COMPILED, DirectCoreUtilityUniFfi.IS_DIRECT_COMPILED)

        // MediaVideoPlayer extractFleetRoutedFields works directly with typed properties
        val baseHost = object : MediaHostCalls {}
        val routed = FleetRoutedMediaHostCalls(
            delegate = baseHost,
            peerEnvironmentId = "peer-1",
            wireTarget = "hub-1@@peer-1",
        )
        val (peer, wire, delegate) = extractFleetRoutedFields(routed)
        assertEquals("peer-1", peer)
        assertEquals("hub-1@@peer-1", wire)
        assertEquals(baseHost, delegate)

        // Verify total reflection hits across app/src/main/java/si/goat/mobile/ is <= 7 (down from 11)
        val mobileRoot = File(appSrc, "main/java/si/goat/mobile")
        var totalHits = 0
        mobileRoot.walkTopDown().filter { it.isFile && (it.extension == "kt" || it.extension == "java") }.forEach { f ->
            val masked = stripCommentsAndStrings(f.readText())
            totalHits += reflectionPattern.findAll(masked).count()
        }
        assertTrue("android-prod-reflection must be <= 7 (was 11), got $totalHits", totalHits <= 7)
    }

    // ---- 3. BotRosterModels override audit: zero accidental UnsupportedOperationException ----

    @Test
    fun botRosterOverrides_liveAndCutoverGatedClientsNeverFallThroughToUnsupportedStub() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val context = ApplicationProvider.getApplicationContext<Context>()
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedPairedHosts(
            store,
            listOf(
                JSONObject()
                    .put("environmentId", "env-bot-1")
                    .put("label", "Mac Studio")
                    .put("nodeId", "node-bot-1")
                    .put("remoteNoisePubB64", "pub-bot-1")
                    .put("deviceId", "dev-bot-1")
                    .put("relays", JSONArray().put("wss://relay.example"))
                    .put("direct", JSONArray()),
            ),
        )
        val pngBytes = byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A)
        val b64Png = android.util.Base64.encodeToString(pngBytes, android.util.Base64.NO_WRAP)
        val live = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            alertContext = context,
            penHttpExecutor = { req, _ ->
                val sink = req.optString("sinkPath", "")
                when (req.optString("path", "")) {
                    "/api/bots/avatars" -> JSONObject().put("status", 200).put("body", """{"avatarPath":"/api/bots/avatars/uploaded.png"}""")
                    "/api/media-gen/generate-image" -> JSONObject().put("status", 200).put("body", """{"libraryItemId":"lib-1"}""")
                    "/api/bots/avatars/from-media" -> JSONObject().put("status", 200).put("body", """{"avatarPath":"/api/bots/avatars/gen.png"}""")
                    "/api/bots/avatars/uploaded.png" -> {
                        if (sink.isNotBlank()) File(sink).writeBytes(pngBytes)
                        JSONObject().put("status", 200).put("contentType", "image/png").put("bodyBase64", b64Png)
                    }
                    else -> JSONObject().put("status", 404).put("body", "{}")
                }
            },
        )
        runCurrent()
        val socketId = bridge.openedManagedSockets.last().second.socketId
        bridge.rpcResponder = { rpc ->
            if (rpc.method == "create_bot") true to """{"botId":"bot-res-1","threadId":"thr-res-1"}"""
            else true to "{}"
        }
        bridge.emitInboundFrame(
            "env-bot-1",
            socketId,
            """{"type":"phone_hello","environmentId":"env-bot-1","label":"Mac Studio","scopes":["orchestration:operate"]}""",
        )
        bridge.emitInboundFrame(
            "env-bot-1",
            socketId,
            """{"type":"bot_changed","subId":"c","bot":{"role":"main","name":"GOAT","botId":"goat","sessionThreadId":"thr-main","face":{"shape":"round"},"defaultModelSelection":{"instanceId":"codex","model":"gpt-5.4"}}}""",
        )
        bridge.emitInboundFrame("env-bot-1", socketId, """{"type":"cards_caught_up","subId":"c"}""")
        bridge.emitInboundFrame(
            "env-bot-1",
            socketId,
            """{"type":"providers","providers":[{"instanceId":"codex","models":[{"id":"gpt-5.4","label":"GPT-5.4"}]}]}""",
        )
        runCurrent()

        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            cutoverState = MutableStateFlow(CutoverMigrationState.NoLegacyData),
            underlyingProvider = { live },
            scope = backgroundScope,
            ioDispatcher = dispatcher,
        )
        runCurrent()

        for (rosterClient: GoatBotRosterClient in listOf(live, gated)) {
            val models = rosterClient.botCreationModels("env-bot-1")
            assertTrue("Expected live botCreationModels to return models without UnsupportedOperationException", models.isNotEmpty())
            val uploadedPath = rosterClient.uploadBotAvatar("env-bot-1", pngBytes, "image/png")
            assertEquals("/api/bots/avatars/uploaded.png", uploadedPath)
            val generatedPath = rosterClient.generateBotAvatar("env-bot-1", "minimalist geometric goat")
            assertEquals("/api/bots/avatars/gen.png", generatedPath)
            val avatarBytes = rosterClient.botAvatarImage("env-bot-1", "/api/bots/avatars/uploaded.png")
            assertTrue(pngBytes.contentEquals(avatarBytes))
            val createRes = rosterClient.createBotWithProfile(
                "env-bot-1",
                BotCreationProfile(
                    name = "Researcher",
                    purpose = "Audits code",
                    avatar = "circle",
                    color = "#18181B",
                    avatarImageUrl = uploadedPath,
                    avatarCrop = "circle",
                ),
                requestId = "req-bot-b11",
            )
            assertNotNull(createRes)
        }
    }
}
