package si.goat.mobile

import android.content.Context
import android.net.LinkProperties
import android.net.NetworkCapabilities
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.app.GoatNativeApplication
import si.goat.mobile.app.PenRoamingRecoveryCoordinator
import si.goat.mobile.app.RoamingNetworkFingerprint
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.DirectCoreUtilityUniFfi
import si.goat.mobile.core.ffi.DirectHostRpcUniFfi
import si.goat.mobile.core.ffi.DirectMobileWireUniFfi
import si.goat.mobile.core.ffi.DirectNativeClientUniFfi
import si.goat.mobile.core.ffi.DirectNotesOutboxUniFfi
import si.goat.mobile.core.ffi.DirectRichMarkdownUniFfi
import si.goat.mobile.core.push.FirebaseTokenProvider
import si.goat.mobile.core.push.GoatPushMessageHandler
import si.goat.mobile.core.push.PlatformFirebaseTokenProvider
import si.goat.mobile.core.push.PushRegistrationClient
import si.goat.mobile.core.push.PushRegistrationState
import si.goat.mobile.core.transport.PenChannel
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta13ZeroReflectionRoamingTest {

    @After
    fun tearDown() {
        GoatPushMessageHandler.resetTokenProviderForTests()
    }

    // ---- Wave A6: 0/18 reflection & UniFFIReflectionSupport deletion ----

    @Test
    fun waveA6_zeroProductionReflectionAndUniFFIReflectionSupportDeleted() {
        val appSrc = locateAppSrcDir()
        val deletedSupport = File(appSrc, "main/java/si/goat/mobile/core/ffi/UniFFIReflectionSupport.kt")
        assertFalse(
            "UniFFIReflectionSupport.kt must be deleted",
            deletedSupport.exists(),
        )

        val reflectionPattern = Regex("""\bjava\s*\.\s*lang\s*\.\s*reflect\b|\bClass\s*(?:\.|::)\s*forName\b""")
        val sourceRoots = listOf(
            File(appSrc, "main/java/si/goat/mobile"),
            File(appSrc, "uniffiDirect/java"),
            File(appSrc, "uniffiStub/java"),
            File(appSrc, "firebaseDirect/java"),
            File(appSrc, "firebaseStub/java"),
        )
        val reflectionOffenders = mutableListOf<String>()
        val supportOffenders = mutableListOf<String>()
        for (root in sourceRoots) {
            assertTrue("Expected source root to exist: ${root.path}", root.isDirectory)
            root.walkTopDown()
                .filter { it.isFile && (it.extension == "kt" || it.extension == "java") }
                .forEach { file ->
                    val masked = stripCommentsAndStrings(file.readText())
                    if (reflectionPattern.containsMatchIn(masked)) {
                        reflectionOffenders += file.relativeTo(appSrc).path
                    }
                    if (masked.contains("UniFFIReflectionSupport")) {
                        supportOffenders += file.relativeTo(appSrc).path
                    }
                }
        }
        assertTrue(
            "Expected ZERO reflection hits across all Android source sets, found: $reflectionOffenders",
            reflectionOffenders.isEmpty(),
        )
        assertTrue(
            "Expected ZERO UniFFIReflectionSupport references across all Android source sets, found: $supportOffenders",
            supportOffenders.isEmpty(),
        )
    }

    @Test
    fun waveA6_firebaseTokenProviderReplacesReflectionAndSyncsToken() {
        val appSrc = locateAppSrcDir()
        assertTrue(
            "Missing firebaseDirect/PlatformFirebaseTokenProvider.kt",
            File(appSrc, "firebaseDirect/java/si/goat/mobile/core/push/PlatformFirebaseTokenProvider.kt").isFile,
        )
        assertTrue(
            "Missing firebaseStub/PlatformFirebaseTokenProvider.kt",
            File(appSrc, "firebaseStub/java/si/goat/mobile/core/push/PlatformFirebaseTokenProvider.kt").isFile,
        )
        assertFalse("Headless unit tests must compile firebaseStub", PlatformFirebaseTokenProvider.IS_FIREBASE_COMPILED)

        var stubCallbackInvoked = false
        var stubToken: String? = "non-null"
        PlatformFirebaseTokenProvider.fetchToken { token ->
            stubCallbackInvoked = true
            stubToken = token
        }
        assertTrue("Stub provider must invoke callback cleanly", stubCallbackInvoked)
        assertNull("Stub provider must return null token", stubToken)

        val ctx = ApplicationProvider.getApplicationContext<Context>()
        val recorded = CopyOnWriteArrayList<Pair<String, String?>>()
        val registeredLatch = CountDownLatch(1)
        val fakeClient = object : PushRegistrationClient {
            override val pushRegistrationState: StateFlow<PushRegistrationState> =
                MutableStateFlow(PushRegistrationState())

            override suspend fun registerFcmPushToken(
                token: String,
                environmentId: String?,
            ): CoreActionResult {
                recorded.add(token to environmentId)
                if (token == "fcm-live-token-beta13") registeredLatch.countDown()
                return CoreActionResult.Accepted
            }

            override suspend fun unregisterFcmPushToken(
                environmentId: String?,
            ): CoreActionResult = CoreActionResult.Accepted
        }
        GoatPushMessageHandler.tokenProvider = FirebaseTokenProvider { onResult ->
            onResult("fcm-live-token-beta13")
        }
        GoatPushMessageHandler.syncTokenForClient(ctx, fakeClient, environmentId = "env-b13")

        assertTrue(
            "Timed out waiting for registerFcmPushToken callback",
            registeredLatch.await(3L, TimeUnit.SECONDS),
        )
        assertEquals("fcm-live-token-beta13", GoatPushMessageHandler.readPersistedToken(ctx))
        assertTrue(
            "Expected registerFcmPushToken to receive live token from FirebaseTokenProvider, got $recorded",
            recorded.any { it.first == "fcm-live-token-beta13" && it.second == "env-b13" },
        )
    }

    @Test
    fun waveA6_dualModeUniFfiAdaptersExistAndStubBehavesSafelyInHeadlessCi() {
        val appSrc = locateAppSrcDir()
        val dualModeFiles = listOf(
            "DirectCoreUtilityUniFfi.kt",
            "DirectMobileWireUniFfi.kt",
            "DirectRichMarkdownUniFfi.kt",
            "DirectHostRpcUniFfi.kt",
            "DirectNotesOutboxUniFfi.kt",
            "DirectNativeClientUniFfi.kt",
        )
        for (fileName in dualModeFiles) {
            assertTrue(
                "Missing uniffiDirect/$fileName",
                File(appSrc, "uniffiDirect/java/si/goat/mobile/core/ffi/$fileName").isFile,
            )
            assertTrue(
                "Missing uniffiStub/$fileName",
                File(appSrc, "uniffiStub/java/si/goat/mobile/core/ffi/$fileName").isFile,
            )
        }

        // All 6 dual-mode adapters must agree on compile-time mode (uniffiDirect vs uniffiStub).
        val directMode = DirectNativeClientUniFfi.IS_DIRECT_COMPILED
        assertEquals(directMode, DirectCoreUtilityUniFfi.IS_DIRECT_COMPILED)
        assertEquals(directMode, DirectMobileWireUniFfi.IS_DIRECT_COMPILED)
        assertEquals(directMode, DirectRichMarkdownUniFfi.IS_DIRECT_COMPILED)
        assertEquals(directMode, DirectHostRpcUniFfi.IS_DIRECT_COMPILED)
        assertEquals(directMode, DirectNotesOutboxUniFfi.IS_DIRECT_COMPILED)

        if (!directMode) {
            assertEquals("The stand-in answers as the core does", "drop", DirectCoreUtilityUniFfi.deriveBotFace("bot-1").shape)
            assertFalse(DirectCoreUtilityUniFfi.penForgetPaths())
            assertNull(DirectCoreUtilityUniFfi.penRetireTunnels())
            assertNull(DirectHostRpcUniFfi.tryCreate(128))
            assertNull(DirectRichMarkdownUniFfi.parseRichMarkdownOrNull("hello"))
            assertNull(DirectRichMarkdownUniFfi.openStreamingSessionOrNull())
            assertFalse(DirectNativeClientUniFfi.isAvailable())

            var threwUnsupported = false
            try {
                DirectNativeClientUniFfi.openSession(
                    conversationsDbPath = "/tmp/conv.sqlite",
                    shellStorePath = null,
                    penChannel = PenChannel.RELEASE,
                    directHintsPath = null,
                )
            } catch (_: UnsupportedOperationException) {
                threwUnsupported = true
            }
            assertTrue("Stub DirectNativeClientUniFfi.openSession must throw UnsupportedOperationException", threwUnsupported)
        }
    }

    // ---- Wave A2: Roaming recovery debounce + penForgetPaths / penRetireTunnels ----

    @Test
    fun waveA2_roamingTransitionsDebounceAndDispatchForgetPathsAndRetireTunnels() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val events = mutableListOf<String>()
        val forgetCalls = AtomicInteger(0)
        val retireCalls = AtomicInteger(0)
        val networkAvailableCalls = AtomicInteger(0)

        val coordinator = PenRoamingRecoveryCoordinator(
            scope = backgroundScope,
            dispatcher = dispatcher,
            debounceMs = 300L,
            onForgetPaths = {
                forgetCalls.incrementAndGet()
                events += "forgetPaths"
                true
            },
            onRetireTunnels = {
                retireCalls.incrementAndGet()
                events += "retireTunnels"
                2
            },
            onNetworkAvailable = {
                networkAvailableCalls.incrementAndGet()
                events += "onNetworkAvailable"
            },
        )

        // 1. Initial boot network callbacks establish baseline without storming penForgetPaths/penRetireTunnels.
        coordinator.onAvailable(networkKey = "net-100")
        coordinator.onCapabilitiesChanged(
            networkKey = "net-100",
            capabilitiesFingerprint = "wifi|internet|validated",
        )
        coordinator.onLinkPropertiesChanged(
            networkKey = "net-100",
            linkFingerprint = "wlan0|192.168.1.10|dns=192.168.1.1|domains=",
        )
        advanceTimeBy(500L)
        runCurrent()
        assertEquals("Initial registration must still notify onNetworkAvailable", 1, networkAvailableCalls.get())
        assertEquals("Initial registration must not spuriously call penForgetPaths", 0, forgetCalls.get())
        assertEquals("Initial registration must not spuriously call penRetireTunnels", 0, retireCalls.get())

        // 2. Noisy RSSI/bandwidth ticks with identical topology fingerprint must NOT trigger roaming recovery.
        repeat(5) {
            coordinator.onCapabilitiesChanged(
                networkKey = "net-100",
                capabilitiesFingerprint = "wifi|internet|validated",
            )
        }
        advanceTimeBy(500L)
        runCurrent()
        assertEquals(0, forgetCalls.get())
        assertEquals(0, retireCalls.get())

        // 3. Wi-Fi -> Cellular + Tailscale VPN handover emits a burst of callbacks within 100ms;
        //    debounce MUST coalesce the entire burst into ONE forgetPaths + retireTunnels + onNetworkAvailable cycle.
        events.clear()
        coordinator.onLost(networkKey = "net-100")
        coordinator.onAvailable(networkKey = "net-101")
        advanceTimeBy(50L)
        coordinator.onCapabilitiesChanged(
            networkKey = "net-101",
            capabilitiesFingerprint = "cell|vpn|internet|validated",
        )
        advanceTimeBy(50L)
        coordinator.onLinkPropertiesChanged(
            networkKey = "net-101",
            linkFingerprint = "rmnet0|100.64.0.12|dns=100.100.100.100|domains=tail.ts.net",
        )
        // Before debounce window expires: nothing fired yet.
        advanceTimeBy(200L)
        runCurrent()
        assertEquals("Debounce must hold burst until quiet window elapses", 0, forgetCalls.get())

        // Once debounce expires: exactly 1 forgetPaths -> 1 retireTunnels -> 1 onNetworkAvailable!
        advanceTimeBy(150L)
        runCurrent()
        assertEquals(1, forgetCalls.get())
        assertEquals(1, retireCalls.get())
        assertEquals(listOf("forgetPaths", "retireTunnels", "onNetworkAvailable"), events)

        // 4. Same network VPN/Tailscale link-properties DNS/IP change (e.g. Tailscale toggle) triggers recovery.
        events.clear()
        coordinator.onLinkPropertiesChanged(
            networkKey = "net-101",
            linkFingerprint = "tun0|100.64.0.99|dns=100.100.100.100|domains=tail.ts.net",
        )
        advanceTimeBy(350L)
        runCurrent()
        assertEquals(2, forgetCalls.get())
        assertEquals(2, retireCalls.get())
        assertEquals(listOf("forgetPaths", "retireTunnels", "onNetworkAvailable"), events)

        // 5. Foreground resume triggers penForgetPaths + penRetireTunnels cleanly (even without network callback).
        events.clear()
        coordinator.onForegroundResume()
        advanceTimeBy(350L)
        runCurrent()
        assertEquals(3, forgetCalls.get())
        assertEquals(3, retireCalls.get())
        assertEquals(listOf("forgetPaths", "retireTunnels"), events)
    }

    @Test
    fun waveA2_roamingCoordinatorHandlesOutOfOrderLostAndColdStartForegroundWithoutEscalation() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val events = CopyOnWriteArrayList<String>()
        val coordinator = PenRoamingRecoveryCoordinator(
            scope = this,
            dispatcher = dispatcher,
            debounceMs = 350L,
            onForgetPaths = {
                events.add("forgetPaths")
                true
            },
            onRetireTunnels = {
                events.add("retireTunnels")
                1
            },
            onNetworkAvailable = {
                events.add("onNetworkAvailable")
            },
        )

        // Cold start: onForegroundResume() arrives before initial capabilities/link baselines.
        // Baseline arrival must NOT escalate foreground-only resume into onNetworkAvailable.
        coordinator.onForegroundResume()
        coordinator.onCapabilitiesChanged("net-cold", "wifi|internet|validated|not_vpn|unmetered")
        coordinator.onLinkPropertiesChanged("net-cold", "wlan0|192.168.1.5|dns=1.1.1.1|domains=")
        advanceTimeBy(350L)
        runCurrent()
        assertEquals(listOf("forgetPaths", "retireTunnels"), events)

        // Out-of-order handover: onLost(net-cold) -> onCapabilitiesChanged(net-cell) -> onAvailable(net-cell).
        // Must clear networkLostSinceLastAvailable on networkChanged so onAvailable(net-cell) does not
        // wipe net-cell's capabilities fingerprint or double-fire recovery.
        events.clear()
        coordinator.onLost("net-cold")
        coordinator.onCapabilitiesChanged("net-cell", "cell|internet|validated|not_vpn")
        coordinator.onAvailable("net-cell")
        advanceTimeBy(350L)
        runCurrent()
        assertEquals(listOf("forgetPaths", "retireTunnels", "onNetworkAvailable"), events)

        // Repeated identical capabilities tick on net-cell must still be suppressed (fingerprint preserved).
        events.clear()
        coordinator.onCapabilitiesChanged("net-cell", "cell|internet|validated|not_vpn")
        advanceTimeBy(500L)
        runCurrent()
        assertTrue("Identical net-cell capabilities tick must be suppressed, got $events", events.isEmpty())
    }

    @Test
    fun waveA2_roamingCoordinatorGenerationGuardPreventsSupersededDebounceJobFromFiring() = runTest {
        // With debounceMs = 0L, scheduling a second recovery before the first coroutine runs
        // verifies generation guarding prevents the superseded coroutine from stealing state or double-firing.
        val dispatcher = StandardTestDispatcher(testScheduler)
        val events = CopyOnWriteArrayList<String>()
        val coordinator = PenRoamingRecoveryCoordinator(
            scope = this,
            dispatcher = dispatcher,
            debounceMs = 0L,
            onForgetPaths = {
                events.add("forgetPaths")
                true
            },
            onRetireTunnels = {
                events.add("retireTunnels")
                1
            },
            onNetworkAvailable = {
                events.add("onNetworkAvailable")
            },
        )

        coordinator.onAvailable("net-1")
        runCurrent()
        events.clear()

        coordinator.onAvailable("net-2")
        coordinator.onForegroundResume()
        runCurrent()
        assertEquals(
            "Superseded job must bail out; only the latest generation fires once with preserved notifyNetworkAvailable",
            listOf("forgetPaths", "retireTunnels", "onNetworkAvailable"),
            events,
        )
    }

    @Test
    fun waveA6_applicationNativeBridgeLinkMatchesDirectCompileFlagInStubBuilds() {
        val directMode = DirectNativeClientUniFfi.IS_DIRECT_COMPILED
        assertEquals(
            "isUniFfiNativeBridgeLinked must match DirectNativeClientUniFfi.IS_DIRECT_COMPILED on non-robolectric fingerprint",
            directMode,
            GoatNativeApplication.isUniFfiNativeBridgeLinked(fingerprint = "google/husky/husky:15"),
        )
        assertEquals(
            if (directMode) "available" else "uniffi_stub_build",
            GoatNativeApplication.uniFfiAvailabilityDiagnostic(fingerprint = "google/husky/husky:15"),
        )
        assertFalse(
            "Robolectric fingerprint must still gate native bridge link to false",
            GoatNativeApplication.isUniFfiNativeBridgeLinked(fingerprint = "robolectric"),
        )
        assertEquals(
            "robolectric_jvm_fingerprint",
            GoatNativeApplication.uniFfiAvailabilityDiagnostic(fingerprint = "robolectric"),
        )
    }

    @Test
    fun waveA2_fingerprintHelpersAndApplicationCallbackOverrideCapabilitiesAndLinkProperties() {
        // Verify fingerprint helpers handle Robolectric NetworkCapabilities / LinkProperties safely
        val caps = NetworkCapabilities()
        val lp = LinkProperties()
        assertNotNull(RoamingNetworkFingerprint.fromCapabilities(caps))
        assertNotNull(RoamingNetworkFingerprint.fromLinkProperties(lp))

        // Verify GoatNativeApplication wires onCapabilitiesChanged + onLinkPropertiesChanged + foreground resume
        val appSrc = locateAppSrcDir()
        val appCode = File(appSrc, "main/java/si/goat/mobile/app/GoatNativeApplication.kt").readText()
        assertTrue(
            "GoatNativeApplication must override onCapabilitiesChanged",
            appCode.contains("override fun onCapabilitiesChanged("),
        )
        assertTrue(
            "GoatNativeApplication must override onLinkPropertiesChanged",
            appCode.contains("override fun onLinkPropertiesChanged("),
        )
        assertTrue(
            "GoatNativeApplication must invoke penForgetPaths via DirectCoreUtilityUniFfi",
            appCode.contains("DirectCoreUtilityUniFfi.penForgetPaths"),
        )
        assertTrue(
            "GoatNativeApplication must retire the old tunnels",
            appCode.contains("retireOldPenTunnels()"),
        )
        val linkCode = File(appSrc, "main/java/si/goat/mobile/core/transport/LinkHealth.kt").readText()
        assertTrue("Only the stale ones where the library can tell", linkCode.contains("DirectLinkHealthUniFfi.penRetireStaleTunnels()"))
        assertTrue("All of them otherwise", linkCode.contains("DirectCoreUtilityUniFfi.penRetireTunnels()"))
    }

    private fun locateAppSrcDir(): File {
        val candidates = listOf(
            File("src"),
            File("app/src"),
            File("apps/mobile-android/app/src"),
        )
        return candidates.firstOrNull { File(it, "main/java/si/goat/mobile").isDirectory }
            ?: error("Unable to locate apps/mobile-android/app/src from ${File(".").absolutePath}")
    }

    private fun stripCommentsAndStrings(src: String): String {
        val out = src.toCharArray()
        var i = 0
        val n = src.length
        while (i < n) {
            if (src[i] == '/' && i + 1 < n && src[i + 1] == '/') {
                while (i < n && src[i] != '\n') out[i++] = ' '
            } else if (src[i] == '/' && i + 1 < n && src[i + 1] == '*') {
                out[i++] = ' '
                out[i++] = ' '
                var depth = 1
                while (i < n && depth > 0) {
                    if (src[i] == '/' && i + 1 < n && src[i + 1] == '*') {
                        depth++; out[i++] = ' '; out[i++] = ' '
                    } else if (src[i] == '*' && i + 1 < n && src[i + 1] == '/') {
                        depth--; out[i++] = ' '; out[i++] = ' '
                    } else {
                        if (src[i] != '\n') out[i] = ' '
                        i++
                    }
                }
            } else if (src[i] == '"') {
                if (i + 2 < n && src[i + 1] == '"' && src[i + 2] == '"') {
                    out[i++] = ' '; out[i++] = ' '; out[i++] = ' '
                    while (i < n) {
                        if (i + 2 < n && src[i] == '"' && src[i + 1] == '"' && src[i + 2] == '"') {
                            out[i++] = ' '; out[i++] = ' '; out[i++] = ' '
                            break
                        }
                        if (src[i] != '\n') out[i] = ' '
                        i++
                    }
                } else {
                    out[i++] = ' '
                    while (i < n && src[i] != '"' && src[i] != '\n') {
                        if (src[i] == '\\' && i + 1 < n) { out[i++] = ' '; out[i++] = ' ' }
                        else out[i++] = ' '
                    }
                    if (i < n && src[i] == '"') out[i++] = ' '
                }
            } else {
                i++
            }
        }
        return String(out)
    }
}
