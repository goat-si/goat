package si.goat.mobile

import android.content.Context
import android.net.LinkProperties
import android.net.NetworkCapabilities
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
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

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta13ZeroReflectionRoamingTest {

    @After
    fun tearDown() {
        GoatPushMessageHandler.resetTokenProviderForTests()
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

    private fun TestScope.coordinator(events: MutableList<String>, debounceMs: Long = 350L) = PenRoamingRecoveryCoordinator(
        scope = backgroundScope,
        dispatcher = StandardTestDispatcher(testScheduler),
        debounceMs = debounceMs,
        onForgetPaths = { events.add("forgetPaths") },
        onRetireTunnels = { events += "retireTunnels"; 2 },
        onEvictHttpPools = { events += "evictHttpPools" },
        onNetworkAvailable = { events += "onNetworkAvailable" },
    )

    private fun TestScope.eventsAfter(ms: Long, events: MutableList<String>): List<String> {
        advanceTimeBy(ms)
        runCurrent()
        return events.toList().also { events.clear() }
    }

    @Test
    fun waveA2_roamingTransitionsDebounceAndDispatchOnceEach() = runTest {
        val events = mutableListOf<String>()
        val coordinator = coordinator(events)
        val wifi = "wifi|internet|validated"
        coordinator.onAvailable("net-100")
        coordinator.onCapabilitiesChanged("net-100", wifi)
        coordinator.onLinkPropertiesChanged("net-100", "wlan0|192.168.1.10|dns=192.168.1.1|domains=")
        assertEquals("The first network replaces nothing", listOf("onNetworkAvailable"), eventsAfter(500L, events))
        repeat(5) { coordinator.onCapabilitiesChanged("net-100", wifi) }
        assertEquals("Signal strength is no other network", emptyList<String>(), eventsAfter(500L, events))

        coordinator.onLost("net-100")
        coordinator.onAvailable("net-101")
        advanceTimeBy(50L)
        coordinator.onCapabilitiesChanged("net-101", "cell|vpn|internet|validated")
        advanceTimeBy(50L)
        coordinator.onLinkPropertiesChanged("net-101", "rmnet0|100.64.0.12|dns=100.100.100.100|domains=tail.ts.net")
        assertEquals("The burst has to end first", emptyList<String>(), eventsAfter(300L, events))
        assertEquals("One cycle for the whole burst", NEW_NETWORK, eventsAfter(100L, events))

        coordinator.onLinkPropertiesChanged("net-101", "tun0|100.64.0.99|dns=100.100.100.100|domains=tail.ts.net")
        assertEquals("Tailscale on the same network", NEW_NETWORK, eventsAfter(400L, events))
        coordinator.onForegroundResume()
        assertEquals("Coming back is no other network", SAME_NETWORK, eventsAfter(400L, events))
    }

    @Test
    fun waveA2_roamingCoordinatorHandlesOutOfOrderLostAndColdStartForegroundWithoutEscalation() = runTest {
        val events = mutableListOf<String>()
        val coordinator = coordinator(events)
        val cell = "cell|internet|validated|not_vpn"
        coordinator.onForegroundResume()
        coordinator.onCapabilitiesChanged("net-cold", "wifi|internet|validated|not_vpn|unmetered")
        coordinator.onLinkPropertiesChanged("net-cold", "wlan0|192.168.1.5|dns=1.1.1.1|domains=")
        assertEquals(SAME_NETWORK, eventsAfter(400L, events))

        coordinator.onLost("net-cold")
        coordinator.onCapabilitiesChanged("net-cell", cell)
        coordinator.onAvailable("net-cell")
        assertEquals(NEW_NETWORK, eventsAfter(400L, events))
        coordinator.onCapabilitiesChanged("net-cell", cell)
        assertEquals("The fingerprint of net-cell is kept", emptyList<String>(), eventsAfter(500L, events))
    }

    @Test
    fun waveA2_roamingCoordinatorGenerationGuardPreventsSupersededDebounceJobFromFiring() = runTest {
        val events = mutableListOf<String>()
        val coordinator = coordinator(events, debounceMs = 0L)
        coordinator.onAvailable("net-1")
        eventsAfter(0L, events)
        coordinator.onAvailable("net-2")
        coordinator.onForegroundResume()
        assertEquals("Only the latest generation, still as a new network", NEW_NETWORK, eventsAfter(0L, events))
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

    private companion object {
        val SAME_NETWORK = listOf("forgetPaths", "retireTunnels")
        val NEW_NETWORK = SAME_NETWORK + listOf("evictHttpPools", "onNetworkAvailable")
    }
}
