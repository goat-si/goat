package si.goat.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.auth.FfiCloudAuthConfig
import si.goat.mobile.core.auth.FfiDpopPublicJwk
import si.goat.mobile.core.auth.RustDpopSignerBridge
import si.goat.mobile.core.auth.RustSecretStoreBridge
import si.goat.mobile.core.ffi.DirectCloudAuthUniFfi
import si.goat.mobile.core.ffi.DirectHostRpcUniFfi
import si.goat.mobile.core.ffi.DirectMobileWireUniFfi
import si.goat.mobile.core.ffi.DirectNativeClientUniFfi
import si.goat.mobile.core.ffi.DirectSupervisorUniFfi
import si.goat.mobile.core.ffi.DirectThreadSessionUniFfi
import si.goat.mobile.core.ffi.DirectWave19BinaryWsAndPushUniFfi
import si.goat.mobile.core.ffi.DirectWave19RoutingAndDeliveryUniFfi
import si.goat.mobile.core.ffi.RustBotChatCleanViewInput
import si.goat.mobile.core.ffi.RustBotChatItemKind
import si.goat.mobile.core.ffi.RustDeviceStreamImageFormat
import si.goat.mobile.core.ffi.RustDeviceStreamInput
import si.goat.mobile.core.ffi.RustDeviceStreamSessionConfig
import si.goat.mobile.core.ffi.RustHydratedThreadMetadata
import si.goat.mobile.core.ffi.RustInternalDeliveryInput
import si.goat.mobile.core.ffi.RustRemoteCommandGateFlags
import si.goat.mobile.core.ffi.RustRemoteGateCheckResult
import si.goat.mobile.core.ffi.RustRemoteSubscriptionCapabilities
import si.goat.mobile.core.ffi.RustRemoteSubscriptionTopic
import si.goat.mobile.core.ffi.RustRemoteSubscriptionTransportMode
import si.goat.mobile.core.ffi.RustRoutedRpcResult
import si.goat.mobile.core.ffi.Wave2DirectCorePlatformUniFfi
import si.goat.mobile.core.push.RustDiagnosticsAndNotificationBridge
import si.goat.mobile.core.push.RustPushPlatform
import si.goat.mobile.core.rpc.MobileWireFfi
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.SupervisorFleetConfig
import si.goat.mobile.features.liveview.RustLiveViewAccessMode
import java.io.File

/**
 * FFI-Rebuild-0 verification suite proving both `uniffiDirect` and `uniffiStub` compilation,
 * parity, `<800L` / zero-reflection / zero-`java.util.Base64` hygiene, Gradle Wave 19-R gate
 * markers, and iOS vendor sync script presence.
 */
class Wave19RDirectAndStubUniFfiTest {
    private fun locateRepoRoot(): File {
        var cur: File? = File(System.getProperty("user.dir") ?: ".").canonicalFile
        while (cur != null) {
            if (File(cur, "apps/mobile-android/app/build.gradle.kts").isFile) return cur
            cur = cur.parentFile
        }
        error("Could not locate repo root from ${System.getProperty("user.dir")}")
    }

    @Test
    fun allPairedShimsAgreeOnCompileModeAndRespectSizeAndHygieneRatchets() {
        val directMode = DirectNativeClientUniFfi.IS_DIRECT_COMPILED
        assertEquals(directMode, DirectSupervisorUniFfi.IS_DIRECT_COMPILED)
        assertEquals(directMode, DirectMobileWireUniFfi.IS_DIRECT_COMPILED)
        assertEquals(directMode, DirectHostRpcUniFfi.IS_DIRECT_COMPILED)
        assertEquals(directMode, Wave2DirectCorePlatformUniFfi.IS_DIRECT_COMPILED)
        assertEquals(directMode, DirectCloudAuthUniFfi.IS_DIRECT_COMPILED)
        assertEquals(directMode, DirectThreadSessionUniFfi.IS_DIRECT_COMPILED)
        assertEquals(directMode, DirectWave19RoutingAndDeliveryUniFfi.IS_DIRECT_COMPILED)
        assertEquals(directMode, DirectWave19BinaryWsAndPushUniFfi.IS_DIRECT_COMPILED)

        val repoRoot = locateRepoRoot()
        val appSrc = File(repoRoot, "apps/mobile-android/app/src")
        val requiredPaired = listOf(
            "DirectCloudAuthUniFfi.kt",
            "DirectThreadSessionUniFfi.kt",
            "DirectWave19RoutingAndDeliveryUniFfi.kt",
            "DirectWave19BinaryWsAndPushUniFfi.kt",
            "DirectNativeClientUniFfi.kt",
            "DirectSupervisorUniFfi.kt",
            "DirectMobileWireUniFfi.kt",
            "DirectHostRpcUniFfi.kt",
            "Wave2DirectCorePlatformUniFfi.kt",
        )
        for (name in requiredPaired) {
            val directFile = File(appSrc, "uniffiDirect/java/si/goat/mobile/core/ffi/$name")
            val stubFile = File(appSrc, "uniffiStub/java/si/goat/mobile/core/ffi/$name")
            assertTrue("Missing direct shim: $name", directFile.isFile)
            assertTrue("Missing stub shim: $name", stubFile.isFile)
        }

        // Walk ALL `.kt` files across both `src/uniffiDirect` and `src/uniffiStub` (including
        // helper/mapper splits) so no file escapes the <800L, zero-reflection, zero-Base64 gates.
        for (sourceSetDir in listOf(File(appSrc, "uniffiDirect"), File(appSrc, "uniffiStub"))) {
            assertTrue("Missing source set dir: ${sourceSetDir.path}", sourceSetDir.isDirectory)
            val ktFiles = sourceSetDir.walkTopDown().filter { it.isFile && it.extension == "kt" }.toList()
            assertTrue("Expected .kt files under ${sourceSetDir.path}", ktFiles.isNotEmpty())
            for (file in ktFiles) {
                val text = file.readText()
                val lines = text.lines().size
                assertTrue("${file.path} has $lines lines (must be < 800)", lines < 800)
                assertFalse("${file.path} must not use Class.forName", text.contains("Class.forName"))
                assertFalse("${file.path} must not use java.lang.reflect", text.contains("java.lang.reflect"))
                assertFalse("${file.path} must not use java.util.Base64", text.contains("java.util.Base64"))
            }
        }
    }

    @Test
    fun gradleBuildGateChecksAllWave19RMarkersAndIosSyncScriptExists() {
        val repoRoot = locateRepoRoot()
        val buildGradle = File(repoRoot, "apps/mobile-android/app/build.gradle.kts").readText()
        val requiredMarkers = listOf(
            "SettingsSuiteStoreHandle",
            "MediaStudioStoreHandle",
            "PenMediaDiskCache",
            "DeviceStreamSessionHandle",
            "LiveVoiceV2TransportHandle",
            "wireBuildRoutedRpcEnvelope",
            "remoteCatalogLookupCardMetadata",
            "routeHostFrameJson",
        )
        for (marker in requiredMarkers) {
            assertTrue("build.gradle.kts must gate on $marker", buildGradle.contains(marker))
        }

        val syncScript = File(repoRoot, "apps/mobile-ios/scripts/sync-goat-client-core.sh")
        assertTrue("Missing iOS vendor sync script", syncScript.isFile)
        assertTrue("iOS vendor sync script must be executable", syncScript.canExecute())
    }

    @Test
    fun cloudAuthAndThreadSessionShimsCompileAndFailSafelyWithoutNativeSo() {
        val secretStore = object : RustSecretStoreBridge {
            override fun getSecret(key: String): String? = null
            override fun setSecret(key: String, value: String) = Unit
            override fun deleteSecret(key: String) = Unit
        }
        val dpopSigner = object : RustDpopSignerBridge {
            override fun publicKeyJwk(): FfiDpopPublicJwk = FfiDpopPublicJwk("EC", "P-256", "AA", "BB")
            override fun signEs256(signingInput: ByteArray): ByteArray = ByteArray(64)
        }

        val directMode = DirectCloudAuthUniFfi.IS_DIRECT_COMPILED
        if (!directMode) {
            assertNull(DirectCloudAuthUniFfi.defaultCloudAuthConfig())
            assertNull(DirectCloudAuthUniFfi.openCloudAuthManager(secretStore, dpopSigner, FfiCloudAuthConfig()))
            assertNull(DirectCloudAuthUniFfi.parsePairingLinkJson("ABCD-1234"))
            assertNull(DirectCloudAuthUniFfi.newPenIdentity())
            assertNull(DirectCloudAuthUniFfi.identityFromNoiseKey("key"))
            assertNull(DirectCloudAuthUniFfi.createPenPairingService(PenChannel.RELEASE))
            assertNull(DirectThreadSessionUniFfi.create())
            assertNull(DirectThreadSessionUniFfi.wrap(Any()))
            assertNull(DirectNativeClientUniFfi.defaultManagedSocketOptions())
            assertNull(DirectNativeClientUniFfi.defaultRootCardsPageQuery())
        } else {
            // In direct-compiled JVM tests without loaded Android .so, LinkageError is caught safely.
            assertNull(DirectCloudAuthUniFfi.defaultCloudAuthConfig())
            assertNull(DirectCloudAuthUniFfi.openCloudAuthManager(secretStore, dpopSigner, FfiCloudAuthConfig()))
            assertNull(DirectCloudAuthUniFfi.parsePairingLinkJson("ABCD-1234"))
            assertNull(DirectCloudAuthUniFfi.newPenIdentity())
            assertNull(DirectCloudAuthUniFfi.identityFromNoiseKey("key"))
            assertNull(DirectCloudAuthUniFfi.createPenPairingService(PenChannel.RELEASE))
            assertNull(DirectThreadSessionUniFfi.create())
            assertNull(DirectThreadSessionUniFfi.wrap("not-a-handle"))
            assertNull(DirectNativeClientUniFfi.defaultManagedSocketOptions())
            assertNull(DirectNativeClientUniFfi.defaultRootCardsPageQuery())
        }
    }

    @Test
    fun wave19RoutingCatalogDeliveryAndBinaryWsShimsCompileAndExecuteSafely() {
        val gateFlags = RustRemoteCommandGateFlags()
        val hydrated = RustHydratedThreadMetadata(
            machineNodeId = "550e8400-e29b-41d4-a716-446655440000",
            machineDisplayName = "Hub",
            rawThreadId = "thr-1",
            title = "Title",
            projectId = null,
            parentThreadId = null,
            workspaceCwd = null,
            workspaceRoot = null,
            worktreePath = null,
            branch = null,
            providerInstanceId = null,
            modelId = null,
            modelOptions = emptyList(),
            interactionMode = null,
            runtimeMode = null,
            titleSeq = null,
            engineSeq = null,
            modeSeq = null,
            workspaceSeq = null,
            highestLineSeq = null,
            hydratedFromReadPage = true,
            hasAuthoritativeCard = false,
        )

        if (!DirectWave19RoutingAndDeliveryUniFfi.IS_DIRECT_COMPILED) {
            assertNull(DirectHostRpcUniFfi.defaultRemoteCommandGateFlags())
            assertNull(DirectHostRpcUniFfi.allSupportedRemoteCommandGateFlags())
            assertEquals(
                RustRoutedRpcResult.Unavailable,
                DirectHostRpcUniFfi.buildRoutedRpcEnvelope("ping", "{}", "node-1", "node-1", "req-1", null),
            )
            assertEquals(
                RustRoutedRpcResult.Unavailable,
                DirectMobileWireUniFfi.buildRoutedRpcEnvelopeWithGates("ping", "{}", "node-1", null, "node-1", "req-1", null, gateFlags),
            )
            assertEquals(
                RustRemoteGateCheckResult.Unavailable,
                DirectMobileWireUniFfi.checkRemoteCommandGate("ping", "{}", MobileWireFfi.WireMachineRef("n", "N"), gateFlags),
            )
            assertNull(DirectMobileWireUniFfi.projectThreadPageJson("{}"))
            assertNull(DirectMobileWireUniFfi.parseRemoteGateFlagsJson("{}"))
            assertNull(DirectMobileWireUniFfi.methodSupportsRemoteMachine("ping"))
            assertNull(DirectMobileWireUniFfi.classifyClientFrameMachineSupport("ping"))

            assertNull(DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogLookupCardMetadata(null, null, "thr-1", null, null))
            assertNull(DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogParseCardMetadataJson("{}", null, null, 1L, 1L, null))
            assertNull(DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogHydrateReadPage("{}", null, "thr-1", null, null))
            assertNull(DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogHydrateReadPageIntoIndexes(null, "{}", null, "thr-1", null, null, 1L))
            assertNull(DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogMergeHydratedMetadata(hydrated, hydrated))
            assertNull(DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogSynthesizeShellCard(hydrated, 1L))
            assertNull(DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogParseHostStatusCapabilities("{}"))
            assertNull(
                DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogPlanPeerSubscriptions(
                    "env-1", emptyList(), RustRemoteSubscriptionCapabilities(),
                    listOf(RustRemoteSubscriptionTopic.PROVIDERS), emptyList(),
                    RustRemoteSubscriptionTransportMode.HUB_RELAYED,
                ),
            )
            assertNull(DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogPlanDirectPeerSubscriptions("peer-1", "Peer", emptyList()))

            assertNull(DirectWave19RoutingAndDeliveryUniFfi.routeHostFrameJson("{}"))
            assertNull(DirectWave19RoutingAndDeliveryUniFfi.knownHostFrameWireTypes())
            assertNull(DirectWave19RoutingAndDeliveryUniFfi.classifyInternalDelivery(RustInternalDeliveryInput("hi")))
            assertNull(DirectWave19RoutingAndDeliveryUniFfi.stripInternalEnvelope("hi"))
            assertNull(DirectWave19RoutingAndDeliveryUniFfi.parseRemoteReports("hi"))
            assertNull(DirectWave19RoutingAndDeliveryUniFfi.parsePrWatchWake("hi"))
            assertNull(DirectWave19RoutingAndDeliveryUniFfi.parseBoardWake("hi"))
            assertNull(DirectWave19RoutingAndDeliveryUniFfi.parseGateScriptOutput("hi"))
            assertNull(DirectWave19RoutingAndDeliveryUniFfi.sanitizeAssistantText("hi", false))
            assertNull(DirectWave19RoutingAndDeliveryUniFfi.isSuppressedAssistantMessage("NO_REPLY", false))
            assertNull(DirectWave19RoutingAndDeliveryUniFfi.isHiddenInBotChat(RustInternalDeliveryInput("hi")))
            assertNull(
                DirectWave19RoutingAndDeliveryUniFfi.evaluateBotChatCleanView(
                    RustBotChatCleanViewInput(true, RustBotChatItemKind.ASSISTANT_MESSAGE, "hi"),
                ),
            )

            val devCfg = RustDeviceStreamSessionConfig("env-1", "dev-1", "host-1", "android", RustLiveViewAccessMode.VIEW_ONLY)
            assertNull(DirectWave19BinaryWsAndPushUniFfi.createDeviceStreamSession(null, devCfg))
            assertNull(DirectWave19BinaryWsAndPushUniFfi.createLiveVoiceV2Transport(null, "env-1", 16_000))
            assertNull(DirectWave19BinaryWsAndPushUniFfi.penIsDeviceStreamRoute("/ws/device-stream"))
            assertNull(DirectWave19BinaryWsAndPushUniFfi.penIsLiveVoiceV2Route("/ws/speech/live/v2/abc"))
            assertNull(DirectWave19BinaryWsAndPushUniFfi.penIsDeviceStreamBinaryFrame(ByteArray(4)))
            assertNull(DirectWave19BinaryWsAndPushUniFfi.penEncodeDeviceStreamFrame(1L, 10, 10, 0L, RustDeviceStreamImageFormat.PNG, true, ByteArray(1)))
            assertNull(DirectWave19BinaryWsAndPushUniFfi.penDecodeDeviceStreamFrame(ByteArray(4)))
            assertNull(DirectWave19BinaryWsAndPushUniFfi.penEncodeDeviceStreamInputJson(RustDeviceStreamInput.Tap(0.5, 0.5)))
            assertNull(DirectWave19BinaryWsAndPushUniFfi.penNormalizeDeviceStreamWsPath("d", "h", "android"))
            assertNull(DirectWave19BinaryWsAndPushUniFfi.penValidateLiveVoicePcm16(ByteArray(4)))
            assertFalse(DirectWave19BinaryWsAndPushUniFfi.sendDeviceStreamInput(null, "s1", RustDeviceStreamInput.ReleaseHid))
            assertFalse(DirectWave19BinaryWsAndPushUniFfi.sendDeviceStreamBinary(null, "s1", ByteArray(2)))
            assertNull(DirectWave19BinaryWsAndPushUniFfi.sendLiveVoicePcm16(null, "s1", ByteArray(4)))
            assertFalse(DirectWave19BinaryWsAndPushUniFfi.sendLiveVoiceControl(null, "s1", "{}"))
            assertNull(DirectWave19BinaryWsAndPushUniFfi.penIsTerminalBinaryFrame(ByteArray(2)))
            assertNull(DirectWave19BinaryWsAndPushUniFfi.penDecodeTerminalBinaryFrame(ByteArray(2)))
            assertNull(DirectWave19BinaryWsAndPushUniFfi.penEncodeTerminalBinaryFrame("s", "t", 1L, 0L, false, false, ByteArray(1)))
            assertNull(DirectWave19BinaryWsAndPushUniFfi.penDecodeTerminalOutputJsonFallback("{}"))
            assertNull(DirectWave19BinaryWsAndPushUniFfi.penEncodeTerminalInputFrame("t", "ls\n", null, null, null))
            assertFalse(DirectWave19BinaryWsAndPushUniFfi.offerTerminalBinary(null, "s1", "r1"))
            assertFalse(DirectWave19BinaryWsAndPushUniFfi.offerTransportCapabilities(null, "s1", "r1", true, false, true))
            assertNull(DirectWave19BinaryWsAndPushUniFfi.isTerminalBinaryGranted(null, "s1"))
            assertFalse(DirectWave19BinaryWsAndPushUniFfi.sendTerminalInput(null, "s1", "t", "ls", null, null, null))
            assertNull(DirectWave19BinaryWsAndPushUniFfi.normalizePushPayloadJson(RustPushPlatform.FCM, "{}"))
            assertNull(DirectWave19BinaryWsAndPushUniFfi.normalizePushPayloadMap(RustPushPlatform.FCM, emptyMap()))
            assertNull(Wave2DirectCorePlatformUniFfi.normalizePushPayloadJson(RustPushPlatform.FCM, "{}"))
            assertNull(Wave2DirectCorePlatformUniFfi.normalizePushPayloadMap(RustPushPlatform.FCM, emptyMap()))
        } else {
            // Exercise direct shim entry points under JVM (safe LinkageError handling when .so is absent).
            val devCfg = RustDeviceStreamSessionConfig("env-1", "dev-1", "host-1", "android", RustLiveViewAccessMode.VIEW_ONLY)
            assertNull(DirectHostRpcUniFfi.defaultRemoteCommandGateFlags())
            assertNull(DirectHostRpcUniFfi.allSupportedRemoteCommandGateFlags())
            assertEquals(
                RustRoutedRpcResult.Unavailable,
                DirectHostRpcUniFfi.buildRoutedRpcEnvelope("ping", "{}", "node-1", "node-1", "req-1", null),
            )
            assertEquals(
                RustRoutedRpcResult.Unavailable,
                DirectMobileWireUniFfi.buildRoutedRpcEnvelopeWithGates("ping", "{}", "node-1", null, "node-1", "req-1", null, gateFlags),
            )
            assertEquals(
                RustRemoteGateCheckResult.Unavailable,
                DirectMobileWireUniFfi.checkRemoteCommandGate("ping", "{}", MobileWireFfi.WireMachineRef("n", "N"), gateFlags),
            )
            assertNull(DirectMobileWireUniFfi.projectThreadPageJson("{}"))
            assertNull(DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogLookupCardMetadata(null, null, "thr-1", null, null))
            assertNull(DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogHydrateReadPage("{}", null, "thr-1", null, null))
            assertNull(DirectWave19RoutingAndDeliveryUniFfi.remoteCatalogMergeHydratedMetadata(hydrated, hydrated))
            assertNull(DirectWave19RoutingAndDeliveryUniFfi.routeHostFrameJson("{}"))
            assertNull(DirectWave19RoutingAndDeliveryUniFfi.classifyInternalDelivery(RustInternalDeliveryInput("hi")))
            assertNull(DirectWave19BinaryWsAndPushUniFfi.createDeviceStreamSession(null, devCfg))
            assertNull(DirectWave19BinaryWsAndPushUniFfi.createLiveVoiceV2Transport(null, "env-1", 16_000))
            assertNull(DirectWave19BinaryWsAndPushUniFfi.penIsDeviceStreamRoute("/ws/device-stream"))
            assertNull(DirectWave19BinaryWsAndPushUniFfi.penIsLiveVoiceV2Route("/ws/speech/live/v2/abc"))
            assertNull(DirectWave19BinaryWsAndPushUniFfi.normalizePushPayloadJson(RustPushPlatform.FCM, "{}"))
            assertNull(DirectWave19BinaryWsAndPushUniFfi.normalizePushPayloadMap(RustPushPlatform.FCM, emptyMap()))
            assertNull(Wave2DirectCorePlatformUniFfi.normalizePushPayloadJson(RustPushPlatform.FCM, "{}"))
            assertNull(Wave2DirectCorePlatformUniFfi.normalizePushPayloadMap(RustPushPlatform.FCM, emptyMap()))
        }

        // Verify additive default methods on SupervisorFleetBinding & RustNotificationCoordinator never break fallback impls.
        DirectSupervisorUniFfi.create(SupervisorFleetConfig()).use { sup ->
            sup.hubFailoverState()
            sup.hubFailoverWatchedIds()
        }
        RustDiagnosticsAndNotificationBridge.createNotificationCoordinator(5_000L).use { notif ->
            notif.normalizePushPayloadMap(RustPushPlatform.FCM, emptyMap())
        }
    }
}
