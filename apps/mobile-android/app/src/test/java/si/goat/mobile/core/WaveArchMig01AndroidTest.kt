package si.goat.mobile.core

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.features.pairing.pairing.PairingHost
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.bots.chat.GoatBotProactiveState
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import java.util.concurrent.atomic.AtomicInteger
import si.goat.mobile.features.bots.BotLibraryContent
import si.goat.mobile.features.bots.BotLibraryListing
import si.goat.mobile.features.library.BotNotes
import si.goat.mobile.features.library.BotNotesException
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.features.devtools.DiffScope
import si.goat.mobile.features.bots.GoatBotLibraryClient
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.library.GoatMemoryClient
import si.goat.mobile.core.rpc.HOST_CALL_NOT_ATTACHED
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.library.MemoryClientException
import si.goat.mobile.features.library.MemoryDocument
import si.goat.mobile.features.library.MemoryFile
import si.goat.mobile.features.library.MemoryStatus
import si.goat.mobile.core.models.NewTaskFleetStartRequest
import si.goat.mobile.core.models.NewTaskFleetStartResult
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.core.models.PALETTE_HOST_NOT_ATTACHED
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.core.ffi.UniFFINativeClientParsers
import si.goat.mobile.core.ffi.UniFFIReflectionSupport
import si.goat.mobile.features.usage.UsageWindowRequest

@OptIn(ExperimentalCoroutinesApi::class)
class WaveArchMig01AndroidTest {

    @Test
    fun cutoverGatedFailsClosedAcrossAllInterfacesAndForwardsPostCutover() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val cutoverState = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.Pending)
        val created = AtomicInteger(0)
        val preview = PreviewGoatCoreClient()
        var closeTabCalls = 0
        var proactiveCalls = 0
        var extendedActionCalls = 0

        val underlying = object : GoatCoreClient by preview,
            ThreadExtendedActionsClient,
            GoatMemoryClient,
            GoatBotLibraryClient {
            override fun goatBotFull(botId: String?, rosterEnvironmentId: String?): GoatBotFullService {
                val base = preview.goatBotFull(botId, rosterEnvironmentId)
                return object : GoatBotFullService by base {
                    override suspend fun closeChatTab(threadId: String) =
                        base.loadSnapshot().also { closeTabCalls += 1 }
                    override suspend fun loadProactiveBriefings(limit: Int): M4CResult<GoatBotProactiveState> {
                        proactiveCalls += 1
                        return M4CResult.Success(GoatBotProactiveState())
                    }
                }
            }
            override suspend fun clearThreadSession(threadId: String): CoreActionResult {
                extendedActionCalls += 1
                return CoreActionResult.Accepted
            }
            override suspend fun createSideChat(threadId: String, prompt: String?): Pair<CoreActionResult, String?> {
                extendedActionCalls += 1
                return CoreActionResult.Accepted to "side-1"
            }
            override suspend fun memoryStatus(environmentId: String): MemoryStatus? = null
            override suspend fun memoryListFiles(environmentId: String): List<MemoryFile> = emptyList()
            override suspend fun memoryReadFile(environmentId: String, path: String): MemoryDocument =
                MemoryDocument(path, "", 0L)
            override suspend fun listBotNotes(environmentId: String): BotNotes = BotNotes(emptyList(), false)
            override suspend fun listBotLibraryFiles(environmentId: String): BotLibraryListing = BotLibraryListing(emptyList())
            override suspend fun readBotLibraryFile(environmentId: String, relativePath: String): BotLibraryContent =
                BotLibraryContent(relativePath, ByteArray(0))
        }

        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.DEV,
            cutoverState = cutoverState,
            underlyingProvider = {
                created.incrementAndGet()
                underlying
            },
            scope = backgroundScope,
            ioDispatcher = dispatcher,
        )
        runCurrent()

        assertTrue("CutoverGatedGoatCoreClient must expose ThreadExtendedActionsClient", gated is ThreadExtendedActionsClient)
        assertEquals(0, created.get())

        // While Pending: ALL calls fail closed with gate reason (never Rejected/Accepted from Unbound template!)
        val submitBlank = gated.submitPairingLink("")
        assertTrue("Blank pairing link while gated must fail closed as Unavailable, got $submitBlank", submitBlank is CoreActionResult.Unavailable)
        val sendBlank = gated.sendMessage("t1", "")
        assertTrue("Blank message while gated must fail closed as Unavailable, got $sendBlank", sendBlank is CoreActionResult.Unavailable)
        assertTrue(gated.clearThreadUnreadBelow("t1") is CoreActionResult.Unavailable)
        assertTrue(gated.clearVolatileCache() is CoreActionResult.Unavailable)
        assertTrue(gated.refreshWorkspace() is CoreActionResult.Unavailable)
        assertTrue(gated.respondToApproval("t1", "r1", ProviderApprovalDecision.ACCEPT) is CoreActionResult.Unavailable)
        assertTrue(gated.signOutCloudAccount() is CoreActionResult.Unavailable)
        assertTrue(gated.consumeIncomingShare("s1") is CoreActionResult.Unavailable)
        val createdThread = gated.createThread("title", null)
        assertTrue(createdThread.first is CoreActionResult.Unavailable && createdThread.second == null)
        val forked = gated.forkThreadFromMessage("t1", "m1")
        assertTrue(forked.first is CoreActionResult.Unavailable && forked.second == null)
        assertTrue(
            gated.startFleetThread(
                NewTaskFleetStartRequest(
                    transportEnvironmentId = "e1",
                    machineEnvironmentId = "e2",
                    projectId = "p1",
                    workspaceRoot = "/tmp",
                    workspaceMode = NewTaskWorkspaceMode.LOCAL,
                    branch = "main",
                    worktreePath = null,
                    startFromOrigin = false,
                    selection = ComposerSelection(),
                    text = "hi",
                    uploadedAttachments = emptyList(),
                    commandId = "cmd-1",
                ),
            ) is NewTaskFleetStartResult.Refused,
        )

        val usageWindow = UsageWindowRequest("2026-12-01", "2026-12-07", "UTC")
        assertTrue(gated.loadDiffSnapshot("t1", DiffScope.WORKING_TREE) is CoreValueResult.Failure)
        assertTrue(gated.loadGitStatus("host-mac-lan", "t1") is CoreValueResult.Failure)
        assertTrue(gated.loadNotesFeed("host-mac-lan") is CoreValueResult.Failure)
        assertTrue(gated.fetchMediaLibrary("host-mac-lan") is CoreValueResult.Failure)
        assertTrue(gated.loadPullRequestEnvironments() is CoreValueResult.Failure)
        assertTrue(gated.loadManagedProjects() is CoreValueResult.Failure)
        assertTrue(gated.getComposerFileAttachmentCapability("host-mac-lan") is CoreValueResult.Failure)
        assertTrue(gated.loadUsageSummary(usageWindow) is CoreValueResult.Failure)
        assertTrue(gated.loadPaletteProjects() is CoreValueResult.Failure)
        assertTrue(gated.listArtifacts("host-mac-lan") is HostCallResult.Failure)
        assertTrue(gated.settingsSuite.loadSnapshot() is M4CResult.Failure)
        assertTrue(gated.goatBotFull(null, null).closeChatTab("t1") is M4CResult.Failure)
        assertTrue(gated.goatBotFull(null, null).loadProactiveBriefings() is M4CResult.Failure)
        assertNull(gated.goatBotFull(null, null).loadAvatarImage("/api/bots/avatars/av_1.png"))
        assertTrue(gated.clearThreadSession("t1") is CoreActionResult.Unavailable)
        assertTrue(gated.createSideChat("t1", null).first is CoreActionResult.Unavailable)

        var threwMemory = false
        try { gated.memoryListFiles("e1") } catch (_: MemoryClientException) { threwMemory = true }
        assertTrue("memoryListFiles must throw MemoryClientException when gated", threwMemory)
        var threwBotNotes = false
        try { gated.listBotNotes("e1") } catch (_: BotNotesException) { threwBotNotes = true }
        assertTrue("listBotNotes must throw BotNotesException when gated", threwBotNotes)
        var threwBotLib = false
        try { gated.listBotLibraryFiles("e1") } catch (_: IllegalStateException) { threwBotLib = true }
        assertTrue("listBotLibraryFiles must throw IllegalStateException when gated", threwBotLib)
        assertEquals("Underlying provider must never be invoked while gated", 0, created.get())

        // After cutover settles: forwards to underlying client
        cutoverState.value = CutoverMigrationState.NoLegacyData
        runCurrent()
        assertEquals(1, created.get())

        assertTrue(gated.loadGitStatus("host-mac-lan", "t1") is CoreValueResult.Success)
        assertTrue(gated.listArtifacts("host-mac-lan") is HostCallResult.Success)
        assertTrue(gated.settingsSuite.loadSnapshot() is M4CResult.Success)
        assertTrue(gated.goatBotFull(null, null).closeChatTab("t1") is M4CResult.Success)
        assertTrue(gated.goatBotFull(null, null).loadProactiveBriefings() is M4CResult.Success)
        assertEquals(1, closeTabCalls)
        assertEquals(1, proactiveCalls)
        assertEquals(CoreActionResult.Accepted, gated.clearThreadSession("t1"))
        assertEquals(CoreActionResult.Accepted to "side-1", gated.createSideChat("t1", "hi"))
        assertEquals(2, extendedActionCalls)

        // Re-gating back to Running must immediately fail closed again
        cutoverState.value = CutoverMigrationState.Running
        runCurrent()
        assertTrue(gated.loadGitStatus("host-mac-lan", "t1") is CoreValueResult.Failure)
        assertTrue(gated.clearThreadSession("t1") is CoreActionResult.Unavailable)
        assertTrue(gated.settingsSuite.loadSnapshot() is M4CResult.Failure)
    }

    @Test
    fun cutoverGatedSuspendsAndResolvesLazilyBeforeInitCollectorRuns() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val cutoverState = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData)
        val created = AtomicInteger(0)
        val preview = PreviewGoatCoreClient()
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.DEV,
            cutoverState = cutoverState,
            underlyingProvider = {
                created.incrementAndGet()
                preview
            },
            scope = backgroundScope,
            ioDispatcher = dispatcher,
        )
        // Do NOT call runCurrent() yet: resolvedClientFlow.value is still null while cutover is allowed.
        assertEquals(0, created.get())
        val gitDeferred = async { gated.loadGitStatus("host-mac-lan", "t1") }
        val settingsDeferred = async { gated.settingsSuite.loadSnapshot() }
        val artifactsDeferred = async { gated.listArtifacts("host-mac-lan") }
        val rosterDeferred = async { gated.retryBotRoster() }
        advanceUntilIdle()

        assertEquals(1, created.get())
        assertTrue(gitDeferred.await() is CoreValueResult.Success)
        assertTrue(settingsDeferred.await() is M4CResult.Success)
        assertTrue(artifactsDeferred.await() is HostCallResult.Success)
        assertEquals(CoreActionResult.Accepted, rosterDeferred.await())
        assertFalse("CutoverGatedGoatCoreClient must not rely on dynamic Proxy instances", java.lang.reflect.Proxy.isProxyClass(gated.settingsSuite.javaClass))
        assertFalse("CutoverGatedGoatCoreClient pairingHost must not rely on dynamic Proxy instances", java.lang.reflect.Proxy.isProxyClass(gated.pairingHost.javaClass))
    }

    @Test
    fun cutoverGatedTf5eFrameBusListenersDelayAttachAndHonorCloseBeforeResolve() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val cutoverState = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.Pending)
        val preview = PreviewGoatCoreClient()
        var previewListener: ((JSONObject) -> Unit)? = null
        var controlListener: ((JSONObject) -> Unit)? = null
        var boardListener: ((JSONObject) -> Unit)? = null
        var browserListener: ((String, JSONObject) -> Unit)? = null
        var cuListener: ((String, JSONObject) -> Unit)? = null
        val closedCount = AtomicInteger(0)
        var attachedCancelledCount = 0

        val liveRpcClient = object : GoatCoreClient by preview, LiveViewHostRpc {
            override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?) =
                CoreValueResult.Success("{}")
            override fun subscribeLiveViewTopic(scopeId: String, environmentId: String?, topic: String, params: JSONObject?) = true
            override fun subscribeLiveViewTopicWithId(scopeId: String, environmentId: String?, topic: String, params: JSONObject?) = "sub-1"
            override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
            override fun registerPreviewFrameListener(subId: String, listener: (JSONObject) -> Unit): AutoCloseable {
                if (subId == "cancelled") attachedCancelledCount += 1 else previewListener = listener
                return AutoCloseable { closedCount.incrementAndGet() }
            }
            override fun registerLiveViewControlListener(threadId: String, listener: (JSONObject) -> Unit): AutoCloseable {
                controlListener = listener
                return AutoCloseable { closedCount.incrementAndGet() }
            }
            override fun registerBoardUpdateListener(listener: (JSONObject) -> Unit): AutoCloseable {
                boardListener = listener
                return AutoCloseable { closedCount.incrementAndGet() }
            }
            override fun registerBrowserTabOwnerListener(listener: (String, JSONObject) -> Unit): AutoCloseable {
                browserListener = listener
                return AutoCloseable { closedCount.incrementAndGet() }
            }
            override fun registerComputerUseStateListener(listener: (String, JSONObject) -> Unit): AutoCloseable {
                cuListener = listener
                return AutoCloseable { closedCount.incrementAndGet() }
            }
            override suspend fun performDeviceHttpGet(environmentId: String?, path: String) = CoreValueResult.Success("{}")
            override suspend fun performDeviceHttpPost(environmentId: String?, path: String, bodyJson: String) = CoreValueResult.Success("{}")
            override suspend fun fetchDeviceHttpBytes(environmentId: String?, path: String) = CoreValueResult.Success(ByteArray(0) to "image/png")
        }

        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.DEV,
            cutoverState = cutoverState,
            underlyingProvider = { liveRpcClient },
            scope = backgroundScope,
            ioDispatcher = dispatcher,
        )
        runCurrent()

        val received = mutableListOf<String>()
        val cancelledHandle = gated.registerPreviewFrameListener("cancelled") { received += "bad" }
        cancelledHandle.close()

        val previewPayload = JSONObject()
        val ctrlPayload = JSONObject()
        val boardPayload = JSONObject()
        val browserPayload = JSONObject()
        val cuPayload = JSONObject()
        var gotPreview: JSONObject? = null
        var gotCtrl: JSONObject? = null
        var gotBoard: JSONObject? = null

        val h1 = gated.registerPreviewFrameListener("sub-1") { gotPreview = it; received += "preview" }
        val h2 = gated.registerLiveViewControlListener("thr-1") { gotCtrl = it; received += "ctrl" }
        val h3 = gated.registerBoardUpdateListener { gotBoard = it; received += "board" }
        val h4 = gated.registerBrowserTabOwnerListener { env, _ -> received += "browser:$env" }
        val h5 = gated.registerComputerUseStateListener { env, _ -> received += "cu:$env" }

        assertNull(previewListener)
        cutoverState.value = CutoverMigrationState.NoLegacyData
        runCurrent()

        assertEquals("Closed handle must never attach after cutover", 0, attachedCancelledCount)
        assertNotNull(previewListener)
        assertNotNull(controlListener)
        assertNotNull(boardListener)
        assertNotNull(browserListener)
        assertNotNull(cuListener)

        previewListener?.invoke(previewPayload)
        controlListener?.invoke(ctrlPayload)
        boardListener?.invoke(boardPayload)
        browserListener?.invoke("env-1", browserPayload)
        cuListener?.invoke("env-2", cuPayload)
        assertEquals(listOf("preview", "ctrl", "board", "browser:env-1", "cu:env-2"), received)
        assertSame(previewPayload, gotPreview)
        assertSame(ctrlPayload, gotCtrl)
        assertSame(boardPayload, gotBoard)

        listOf(h1, h2, h3, h4, h5).forEach { it.close() }
        assertEquals(5, closedCount.get())
    }

    @Test
    fun cutoverGatedInspectPenInviteSuspendsUntilSettledAndFailsClosedOnError() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val preview = PreviewGoatCoreClient()
        val customPairing = object : PairingHost by PairingHost.NotAttached {
            override suspend fun inspectPenInvite(payload: String): String = "inspected:$payload"
        }
        val underlying = object : GoatCoreClient by preview {
            override val pairingHost: PairingHost = customPairing
        }

        val pending = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.Pending)
        val gatedOk = CutoverGatedGoatCoreClient(PenChannel.DEV, pending, { underlying }, backgroundScope, dispatcher)
        val deferredOk = async { gatedOk.pairingHost.inspectPenInvite("abc") }
        runCurrent()
        assertFalse(deferredOk.isCompleted)
        pending.value = CutoverMigrationState.NoLegacyData
        assertEquals("inspected:abc", deferredOk.await())

        val failing = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.Running)
        val gatedFail = CutoverGatedGoatCoreClient(PenChannel.DEV, failing, { underlying }, backgroundScope, dispatcher)
        val deferredFail = async { gatedFail.pairingHost.inspectPenInvite("abc") }
        runCurrent()
        failing.value = CutoverMigrationState.Failed("KeystoreException", retryable = true)
        assertNull(deferredFail.await())
    }

    @Test
    fun unboundGoatCoreClientPreservesInterfaceDefaultsAndBlankValidation() = runTest {
        val unbound = UnboundGoatCoreClient(penChannel = PenChannel.DEV)
        assertTrue(unbound.submitPairingLink("  ") is CoreActionResult.Rejected)
        assertTrue(unbound.sendMessage("t1", "") is CoreActionResult.Rejected)
        assertTrue(unbound.answerInboxQuestion("i1", "") is CoreActionResult.Rejected)
        assertTrue(unbound.answerInlineAsk("t1", "a1", "", emptyList()) is CoreActionResult.Rejected)
        assertEquals(CoreActionResult.Accepted, unbound.clearThreadUnreadBelow("t1"))
        assertEquals(CoreActionResult.Accepted, unbound.clearVolatileCache())
        assertEquals("Just now", unbound.workspace.value.cacheSummary.lastClearedLabel)

        val gitFail = unbound.loadGitStatus("e1", "t1") as CoreValueResult.Failure
        assertEquals(HOST_CALL_NOT_ATTACHED, gitFail.message)
        val attachFail = unbound.getComposerFileAttachmentCapability("e1") as CoreValueResult.Failure
        assertEquals(HOST_CALL_NOT_ATTACHED, attachFail.message)
        val usageFail = unbound.loadUsageSummary(UsageWindowRequest("2026-12-01", "2026-12-07", "UTC")) as CoreValueResult.Failure
        assertEquals(GoatCoreClient.USAGE_NOT_ATTACHED_REASON, usageFail.message)
        val paletteFail = unbound.loadPaletteProjects() as CoreValueResult.Failure
        assertEquals(PALETTE_HOST_NOT_ATTACHED, paletteFail)
        assertEquals(M4CServiceError.CoreBindingNotAttached("loadSnapshot"), (unbound.settingsSuite.loadSnapshot() as M4CResult.Failure).error)
    }

    object SampleSingleton {
        const val tag: String = "singleton-ok"
    }

    data class SampleUnsignedRecord(val id: String, val size: ULong, val count: UInt, val port: UShort)

    data class SampleOutbound(
        val environmentId: String,
        val socketId: String,
        val attachmentEpoch: ULong,
        val requestId: String?,
        val clientRequestId: String?,
        val subscriptionId: String?,
        val payloadJson: String,
    )

    @Test
    fun uniffiReflectionReadObjectInstanceAndParsersCacheWithoutExtraScans() {
        UniFFIReflectionSupport.resetCachesForTest()

        val first = UniFFIReflectionSupport.readObjectInstance(SampleSingleton::class.java.name)
        assertSame(SampleSingleton, first)
        assertSame(SampleSingleton, UniFFIReflectionSupport.readObjectInstance(SampleSingleton::class.java.name))

        val rec = UniFFIReflectionSupport.constructRecord(
            SampleUnsignedRecord::class.java,
            "env-1",
            99L,
            7,
            8080,
        ) as SampleUnsignedRecord
        assertEquals("env-1", rec.id)
        assertEquals(99uL, rec.size)
        assertEquals(7u, rec.count)
        assertEquals(8080u.toUShort(), rec.port)
        assertEquals(99L, UniFFIReflectionSupport.readLong(rec, "size"))
        assertEquals(7, UniFFIReflectionSupport.readInt(rec, "count"))
        assertEquals(8080, UniFFIReflectionSupport.readInt(rec, "port"))

        val outbound = UniFFINativeClientParsers.parseOutboundFrame(
            SampleOutbound("env-1", "sock-1", 4uL, "req-1", "cr-1", null, """{"ok":true}"""),
        )
        assertEquals("env-1", outbound.environmentId)
        assertEquals("sock-1", outbound.socketId)
        assertEquals(4L, outbound.attachmentEpoch)
        assertEquals("""{"ok":true}""", outbound.payloadJson)

        val scansAfterWarmup = UniFFIReflectionSupport.reflectionScanCount.get()
        repeat(50) {
            assertSame(SampleSingleton, UniFFIReflectionSupport.readObjectInstance(SampleSingleton::class.java.name))
            assertEquals(4L, UniFFINativeClientParsers.parseOutboundFrame(
                SampleOutbound("env-1", "sock-1", 4uL, "req-1", "cr-1", null, "{}"),
            ).attachmentEpoch)
        }
        assertEquals(scansAfterWarmup, UniFFIReflectionSupport.reflectionScanCount.get())
    }
}
