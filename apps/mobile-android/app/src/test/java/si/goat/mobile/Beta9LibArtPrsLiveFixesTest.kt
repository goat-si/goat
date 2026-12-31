package si.goat.mobile

import si.goat.mobile.testsupport.foregroundApplication
import si.goat.mobile.testsupport.InMemorySecretStore
import si.goat.mobile.testsupport.MemoryKv
import android.content.Context
import android.content.ContextWrapper
import android.content.SharedPreferences
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.FlowCollector
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withTimeout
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
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.core.media.ArtifactDeleted
import si.goat.mobile.core.media.ArtifactDetail
import si.goat.mobile.core.media.ArtifactKeyValueStore
import si.goat.mobile.core.media.ArtifactListRead
import si.goat.mobile.core.media.ArtifactRecord
import si.goat.mobile.core.media.ArtifactText
import si.goat.mobile.core.media.ArtifactVersionRecord
import si.goat.mobile.core.media.ArtifactWrite
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallError
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.LiveRichContentHost
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.artifacts.ArtifactCache
import si.goat.mobile.features.artifacts.ArtifactCacheEpochStore
import si.goat.mobile.features.artifacts.ArtifactInvalidationEpochStore
import si.goat.mobile.features.artifacts.ArtifactInvalidationEvent
import si.goat.mobile.features.artifacts.ArtifactParityHost
import si.goat.mobile.features.artifacts.ArtifactSavedToWorkspace
import si.goat.mobile.features.artifacts.ArtifactStrings
import si.goat.mobile.features.artifacts.ArtifactsController
import si.goat.mobile.features.artifacts.CachedEntry
import si.goat.mobile.features.artifacts.createArtifactCache
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.library.BotNotes
import si.goat.mobile.features.library.GoatMemoryClient
import si.goat.mobile.features.library.LiveLibraryAndMemoryClients
import si.goat.mobile.features.library.MemoryDocument
import si.goat.mobile.features.library.MemoryFile
import si.goat.mobile.features.library.MemoryStatus
import si.goat.mobile.features.library.memory.MemoryController
import si.goat.mobile.features.library.memory.MemoryLoad
import si.goat.mobile.features.library.memory.MemoryReader
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewViewModel
import si.goat.mobile.features.liveview.overlay.LiveWave11FThreadServices
import si.goat.mobile.features.liveview.overlay.liveWave11FServices
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserControlState
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserController
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserFrame
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSurface
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserTabOwner
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserTab
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserViewModel
import si.goat.mobile.features.liveview.remotebrowser.findActiveThreadAutomation
import si.goat.mobile.features.pairing.flow.PASTE_NOT_PASTED_COPY
import si.goat.mobile.features.prs.data.PullRequestAction
import si.goat.mobile.features.prs.data.PullRequestActionInput
import si.goat.mobile.features.prs.data.PullRequestListState
import si.goat.mobile.features.prs.data.PullRequestMergeMethod
import si.goat.mobile.features.prs.data.PullRequestReactionContent
import si.goat.mobile.features.prs.data.PullRequestReactionInput
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.data.PullRequestUpdateInput
import si.goat.mobile.features.prs.detail.PullRequestDetailViewModel
import si.goat.mobile.features.prs.list.DEFAULT_PR_LIST_CONTROLS
import si.goat.mobile.features.prs.list.PullRequestListPreferences
import si.goat.mobile.features.prs.list.PullRequestSavedView
import si.goat.mobile.features.prs.list.SharedPreferencesPullRequestListPreferencesStore
import si.goat.mobile.features.pullrequests.previewClientWithOfflineMachine
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ToolCallPayload
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.preview.PreviewGoatCoreClient
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta9LibArtPrsLiveFixesTest {
    private val extraScopes = mutableListOf<CoroutineScope>()

    @Before fun setUp() { ArtifactCacheEpochStore.resetForTesting(); ArtifactInvalidationEpochStore.resetForTesting() }
    @After fun tearDown() {
        extraScopes.forEach { it.cancel() }; extraScopes.clear()
        ArtifactCacheEpochStore.resetForTesting(); ArtifactInvalidationEpochStore.resetForTesting()
    }



    private object StubArtifactStrings : ArtifactStrings {
        override fun kindHtml() = "HTML"; override fun kindMarkdown() = "Markdown"; override fun kindSvg() = "SVG"
        override fun kindMermaid() = "Mermaid"; override fun kindChart() = "Chart"; override fun kindCode() = "Code"
        override fun sourceLive() = "Live"; override fun sourceCached() = "Cached"; override fun sourceCachedAt(formattedTime: String) = "Cached $formattedTime"
        override fun sourceUnavailable() = "Unavailable"; override fun rowSubtitle(version: Int, kindLabel: String, sourceLabel: String) = "v$version · $kindLabel · $sourceLabel"
        override fun versionOf(version: Int, versionCount: Int) = "v$version of $versionCount"; override fun latest() = "Latest"
        override fun versionSummaryLatest(versionOf: String, latest: String, machineLabel: String) = "$versionOf ($latest) · $machineLabel"
        override fun versionSummary(versionOf: String, machineLabel: String) = "$versionOf · $machineLabel"
        override fun versionDetail(version: Int, change: String, formattedDate: String) = "v$version · $change · $formattedDate"
        override fun versionChange(change: si.goat.mobile.features.artifacts.ArtifactVersionChange) = change.name.lowercase()
        override fun deleteConfirm(title: String, versionCount: Int) = "Delete $title ($versionCount)?"; override fun deletedNotice() = "Deleted"
        override fun pinLimitError(maxPinned: Int) = "Limit $maxPinned"; override fun pinLimitNote(maxPinned: Int) = "Limit $maxPinned"
        override fun pinOfflineNote(machineLabel: String) = "Offline $machineLabel"; override fun pinChangeFailed() = "Pin failed"
        override fun renameFailed() = "Rename failed"; override fun starChangeFailed() = "Star failed"
        override fun deleteFailed() = "Delete failed"; override fun restoreFailed() = "Restore failed"
        override fun versionConflict() = "Conflict"; override fun versionsLoadFailed() = "Load failed"
    }

    private fun sampleArtifact(id: String = "art-1", v: Int = 1) =
        ArtifactRecord(id, "Artifact $id", "markdown", v, "${id}_v$v", 100L, 10L, false, v, 0)

    private fun sampleVersion(id: String = "art-1", n: Int = 1) =
        ArtifactVersionRecord(id, n, "${id}_v$n", "sha_$n", 10L, false, "create", 10L)

    private fun TestScope.createLibraryHarness(
        envId: String = "env-hub-1",
        remotePeerId: String = "peer-remote-1",
    ): Triple<FakeNativeClientBridge, LiveLibraryAndMemoryClients, String> {
        val bridge = FakeNativeClientBridge()
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val store = InMemorySecretStore()
        store.putString(
            LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
            JSONArray().put(
                JSONObject().put("environmentId", envId).put("label", "Mac Studio").put("nodeId", "node-$envId")
                    .put("remoteNoisePubB64", ApprovalCodec.encode(ByteArray(32) { 0x11 }))
                    .put("deviceId", "phone-dev-1").put("relays", JSONArray().put("wss://relay.example")).put("direct", JSONArray()),
            ).toString(),
        )
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, store, ioDispatcher = dispatcher, applicationContext = foregroundApplication())
        runCurrent()
        val socketId = bridge.openedManagedSockets.last().second.socketId
        bridge.emitChange(NativeClientChange(revision = 1L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = envId, socketId = socketId, attachmentEpoch = 1L, connected = true))
        bridge.emitInboundFrame(envId, socketId, JSONObject().put("type", "phone_hello").put("environmentId", envId).put("label", "Mac Studio").put("phoneId", "phone-01").put("hello", JSONObject().put("protocolVersion", 2)).toString())
        bridge.emitInboundFrame(envId, socketId, JSONObject().put("type", "fleet_summary").put("subId", "sub-fleet").put("seq", 1).put("machines", JSONArray().put(JSONObject().put("machine", JSONObject().put("nodeId", remotePeerId).put("name", "Remote Mac")).put("state", "online").put("running", 1))).toString())
        runCurrent()
        val penHttp = LivePenHttp(
            PenChannel.DEV, { null },
            { PenPhoneIdentityRecord("node-phone", ApprovalCodec.encode(ByteArray(32) { 0x33 }), ApprovalCodec.encode(ByteArray(32) { 0x44 }), ApprovalCodec.encode(ByteArray(32) { 0x22 })) },
            { socketId }, ioDispatcher = dispatcher, execute = { _, _ -> JSONObject().put("status", 200).put("body", "{}") },
        )
        return Triple(bridge, LiveLibraryAndMemoryClients(client.runtime, LiveRichContentHost(client.runtime, penHttp)), envId)
    }

    // ---- P0-8: Guard all 6 LocalUiOnly webhook / app-event RPCs (git_delete_branch now routes remotely per P0-A1) ----

    @Test
    fun p0_8_localUiOnlyRpcs_guardRemoteNonHubHostsAndLatchRefusals() = runTest {
        val (bridge, clients, hubEnvId) = createLibraryHarness(remotePeerId = "peer-remote-1")
        val remoteResults = listOf(
            clients.listWebhookDeliveries("peer-remote-1", "sched-1"),
            clients.replayWebhookDelivery("peer-remote-1", "sched-1", "del-1"),
            clients.testWebhookTask("peer-remote-1", "sched-1", body = "{}"),
            clients.listAppEventCatalog("peer-remote-1"),
            clients.listAppEventAttempts("peer-remote-1", "sched-1"),
            clients.testAppEventTask("peer-remote-1", "sched-1", text = "hello"),
        )
        remoteResults.forEachIndexed { idx, res ->
            assertTrue("Remote LocalUiOnly RPC #$idx must fail locally: $res", res is CoreValueResult.Failure)
            assertEquals("local_ui_only", (res as CoreValueResult.Failure).errorCode)
        }
        assertTrue("Zero RPCs may hit remote non-Hub hosts: ${bridge.sentRpcs.map { it.method }}", bridge.sentRpcs.isEmpty())

        var firstResult: CoreValueResult<*>? = null
        val firstCall = launch {
            firstResult = clients.listWebhookDeliveries(hubEnvId, "sched-1")
        }
        runCurrent()
        assertEquals(1, bridge.sentRpcs.size)
        val sent = bridge.sentRpcs.single()
        // Real Rust host denial wire shape (phone_denial.rs + command_types.rs): permission_denied + phone connection message.
        bridge.emitChange(
            NativeClientChange(
                revision = 2L,
                kind = NativeChangeKind.RPC_RESPONSE_RECEIVED,
                environmentId = hubEnvId,
                requestId = sent.requestId,
                method = sent.method,
                ok = false,
                errorCodeText = "permission_denied",
                errorMessage = "this command is not allowed on a phone connection",
            ),
        )
        runCurrent()
        firstCall.join()
        assertTrue(firstResult is CoreValueResult.Failure)
        assertEquals("local_ui_only", (firstResult as CoreValueResult.Failure).errorCode)
        assertTrue((firstResult as CoreValueResult.Failure).isUnavailable)

        listOf(
            clients.replayWebhookDelivery(hubEnvId, "sched-1", "del-1"),
            clients.testWebhookTask(hubEnvId, "sched-1", body = "{}"),
            clients.listAppEventCatalog(hubEnvId),
            clients.listAppEventAttempts(hubEnvId, "sched-1"),
            clients.testAppEventTask(hubEnvId, "sched-1", text = "hi"),
        ).forEach { res ->
            assertTrue("Latched LocalUiOnly RPC must fail locally", res is CoreValueResult.Failure)
            assertEquals("local_ui_only", (res as CoreValueResult.Failure).errorCode)
        }
        assertEquals("Refusal latch must prevent spamming remaining LocalUiOnly RPCs", 1, bridge.sentRpcs.size)
    }

    // ---- P0-9 (ArtifactsController): Zero main-thread ArtifactCache / EncryptedSharedPreferences I/O ----

    @Test
    fun p0_9_artifactsController_neverPerformsCacheIoOnMainThread() = runBlocking {
        val mainThreadName = Thread.currentThread().name
        val backing = createArtifactCache(MemoryKv(), "env-1")
        val rec = sampleArtifact("art-1", 1)
        val detail = ArtifactDetail(rec, listOf(sampleVersion("art-1", 1)))
        backing.writeList(listOf(rec), now = 100L, complete = true)
        backing.writeDetail(detail, now = 100L)

        val mainThreadCacheCalls = CopyOnWriteArrayList<String>()
        val offMainCacheCalls = CopyOnWriteArrayList<String>()
        fun record(op: String) {
            if (Thread.currentThread().name == mainThreadName) mainThreadCacheCalls.add(op) else offMainCacheCalls.add(op)
        }
        val trackingCache = object : ArtifactCache by backing {
            override fun readList(): CachedEntry<List<ArtifactRecord>>? { record("readList"); return backing.readList() }
            override fun writeList(list: List<ArtifactRecord>, now: Long, complete: Boolean) { record("writeList"); backing.writeList(list, now, complete) }
            override fun readDetail(artifactId: String): CachedEntry<ArtifactDetail>? { record("readDetail"); return backing.readDetail(artifactId) }
            override fun writeDetail(detail: ArtifactDetail, now: Long) { record("writeDetail"); backing.writeDetail(detail, now) }
            override fun readText(artifactId: String, versionId: String, sha: String): CachedEntry<String>? { record("readText"); return backing.readText(artifactId, versionId, sha) }
            override fun writeText(artifactId: String, versionId: String, sha: String, text: String, now: Long) { record("writeText"); backing.writeText(artifactId, versionId, sha, text, now) }
            override fun remove(artifactId: String) { record("remove"); backing.remove(artifactId) }
            override fun removeDetail(artifactId: String) { record("removeDetail"); backing.removeDetail(artifactId) }
            override fun clear() { record("clear"); backing.clear() }
            override fun pinnedIds(list: List<ArtifactRecord>): Set<String> { record("pinnedIds"); return backing.pinnedIds(list) }
        }
        val host = object : GoatRichContentHost {
            override suspend fun listArtifacts(environmentId: String) = HostCallResult.Success(ArtifactListRead(listOf(rec), complete = true))
            override suspend fun getArtifact(environmentId: String, artifactId: String) = HostCallResult.Success(detail)
            override suspend fun readArtifactText(environmentId: String, artifactId: String, version: Int) = HostCallResult.Success(ArtifactText(rec, sampleVersion("art-1", 1), "body"))
        }
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate).also { extraScopes += it }
        val controller = ArtifactsController(host, "env-1", trackingCache, scope, StubArtifactStrings, Dispatchers.Main.immediate, clock = { 200L })
        assertTrue("Constructor must not read cache synchronously on main thread: $mainThreadCacheCalls", mainThreadCacheCalls.isEmpty())

        controller.loadList(connected = true)
        controller.openArtifact(rec, connected = true)
        controller.applyLiveInvalidation(ArtifactInvalidationEvent("env-1", rec.copy(title = "Updated", latestVersion = 2), deleted = false, epoch = 1L))
        withTimeout(5_000L) {
            while (offMainCacheCalls.size < 4) {
                kotlinx.coroutines.yield()
                org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle()
            }
        }
        assertTrue("ArtifactCache must never run on main thread: $mainThreadCacheCalls", mainThreadCacheCalls.isEmpty())
        assertTrue("Expected cache operations on IO dispatcher", offMainCacheCalls.isNotEmpty())
    }

    // ---- P0-9 (PullRequestListPreferences): Uses Dispatchers.IO + apply(), zero commit() on main thread ----

    @Test
    fun p0_9_pullRequestListPreferences_persistsOffMainThreadWithApplyNotCommit() = runBlocking {
        val baseContext = RuntimeEnvironment.getApplication()
        val backingPrefs = baseContext.getSharedPreferences("test_b9_pr_prefs_async", Context.MODE_PRIVATE)
        backingPrefs.edit().clear().commit()

        val mainThreadName = Thread.currentThread().name
        val commitCount = AtomicInteger(0)
        val applyCount = AtomicInteger(0)
        val applyThreads = CopyOnWriteArrayList<String>()
        val spyPrefs = object : SharedPreferences by backingPrefs {
            override fun edit(): SharedPreferences.Editor {
                val delegate = backingPrefs.edit()
                return object : SharedPreferences.Editor by delegate {
                    override fun putString(key: String?, value: String?) = this.also { delegate.putString(key, value) }
                    override fun commit(): Boolean { commitCount.incrementAndGet(); return delegate.commit() }
                    override fun apply() { applyCount.incrementAndGet(); applyThreads.add(Thread.currentThread().name); delegate.apply() }
                }
            }
        }
        val spyContext = object : ContextWrapper(baseContext) {
            override fun getApplicationContext(): Context = this
            override fun getSharedPreferences(name: String?, mode: Int): SharedPreferences = spyPrefs
        }

        val store = SharedPreferencesPullRequestListPreferencesStore(spyContext, "test_b9_pr_prefs_async")
        assertTrue(store.updateListFilters { PullRequestListPreferences("env-1", mapOf("env-1" to DEFAULT_PR_LIST_CONTROLS.copy(state = PullRequestListState.MERGED))) }.isSuccess)
        assertTrue(store.updateSavedViews { listOf(PullRequestSavedView("v1", "Merged", "env-1", DEFAULT_PR_LIST_CONTROLS, "fix")) }.isSuccess)
        assertEquals("SharedPreferences.commit() must not be used", 0, commitCount.get())
        assertEquals("SharedPreferences.apply() must be used for both writes", 2, applyCount.get())
        assertTrue("Persistence must run off main thread: $applyThreads", applyThreads.none { it == mainThreadName })
    }

    // ---- P0-9 (LiveWave11FServices): Zero leaked observeThread coroutine scopes ----

    @Test
    fun p0_9_liveWave11FServices_automationFeedDoesNotLeakObserveThreadCollectors() = runTest {
        val activeCollectors = AtomicInteger(0)
        val backingThreadFlow = MutableStateFlow<ThreadDetailSnapshot?>(
            ThreadDetailSnapshot(
                threadId = "hub-1::thr-1", title = "Live thread", environmentName = "Mac Studio",
                modelLabel = "GPT-5.4", isStreaming = true, projectName = "goat",
                items = listOf(
                    ThreadFeedItem(
                        id = "item-1", kind = ThreadMessageKind.TOOL, authorLabel = "Assistant",
                        body = "Clicking", timestampLabel = "now",
                        toolCall = ToolCallPayload("screen_browser_click", "Safari", "Click", "", ToolCallStatus.RUNNING, "1s"),
                    ),
                ),
            ),
        )
        val countingThreadFlow = @OptIn(kotlinx.coroutines.ExperimentalForInheritanceCoroutinesApi::class) object : StateFlow<ThreadDetailSnapshot?> {
            override val replayCache get() = backingThreadFlow.replayCache
            override val value get() = backingThreadFlow.value
            override suspend fun collect(collector: FlowCollector<ThreadDetailSnapshot?>): Nothing {
                activeCollectors.incrementAndGet()
                try { backingThreadFlow.collect(collector) } finally { activeCollectors.decrementAndGet() }
            }
        }
        val fakeClient = object : GoatCoreClient by PreviewGoatCoreClient(), LiveViewHostRpc {
            override val liveViewDispatcher: CoroutineDispatcher = UnconfinedTestDispatcher(testScheduler)
            override fun threadKey(environmentId: String, threadId: String) = HostScopedThreadId.format(environmentId, threadId)
            override fun observeThread(threadId: String) = countingThreadFlow
            override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?) = CoreValueResult.Success("{}")
            override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
        }

        val threadServices = liveWave11FServices(fakeClient).thread as LiveWave11FThreadServices
        val feedFlow = threadServices.automationFeed("hub-1", "thr-1")
        assertTrue(findActiveThreadAutomation(feedFlow.value).active)
        assertEquals("No background observeThread collector should leak when unsubscribed", 0, activeCollectors.get())

        val seen = mutableListOf<Boolean>()
        val collectJob = launch(UnconfinedTestDispatcher(testScheduler)) { feedFlow.collect { seen += findActiveThreadAutomation(it).active } }
        assertEquals(1, activeCollectors.get())
        assertTrue(seen.last())

        threadServices.onComputerUseStateFrame("hub-1", JSONObject().put("type", "computer_use_state").put("emergencyStopped", true))
        assertFalse(seen.last())
        assertFalse(findActiveThreadAutomation(feedFlow.value).active)

        collectJob.cancel(); runCurrent()
        assertEquals("Cancelling subscriber must release observeThread collector", 0, activeCollectors.get())
    }

    // ---- P1: MemoryController try/finally clearing loading state ----

    @Test
    fun p1_memoryController_neverLeavesLoadingStuckOnNullEnvFailureOrCancel() = runTest {
        val file = MemoryFile("l1/profile.md", 12)
        val noEnv = MemoryController(client = null, environmentId = null, scope = this)
        noEnv.load(); runCurrent()
        assertEquals(MemoryLoad.Unavailable, noEnv.state)

        var failList = false
        val readGate = CompletableDeferred<MemoryDocument>()
        val client = object : GoatMemoryClient {
            override suspend fun memoryStatus(environmentId: String): MemoryStatus? = null
            override suspend fun memoryListFiles(environmentId: String) = if (failList) throw IllegalStateException("host crashed") else listOf(file)
            override suspend fun memoryReadFile(environmentId: String, path: String) = if (failList) readGate.await() else MemoryDocument(path, "hello", 5)
            override suspend fun listBotNotes(environmentId: String) = BotNotes(emptyList())
        }
        val controller = MemoryController(client, "env-1", this)
        controller.load(); runCurrent(); controller.open(file); runCurrent()
        assertTrue(controller.reader is MemoryReader.Ready)

        failList = true
        controller.load(); runCurrent()
        assertTrue(controller.state is MemoryLoad.Error)
        assertFalse("Reader must not remain stuck Loading after load() failure", controller.reader is MemoryReader.Loading)

        controller.open(file); runCurrent()
        assertTrue(controller.reader is MemoryReader.Loading)
        // Reloading while readJob is in flight must bump readerRevision so cancelled readJob never overwrites Loading with Error.
        failList = false
        controller.load(); runCurrent()
        assertTrue("Reload while readJob in flight must settle to Ready, got ${controller.reader}", controller.reader is MemoryReader.Ready)

        failList = true
        controller.open(file); runCurrent()
        assertTrue(controller.reader is MemoryReader.Loading)
        controller.cancel(); runCurrent()
        assertFalse("Reader must not remain stuck Loading after cancel()", controller.reader is MemoryReader.Loading)
    }

    // ---- P1: ArtifactsMutations try/finally clearing busy flags ----

    @Test
    fun p1_artifactsMutations_clearsBusyFlagsOnThrowAndStaleCache() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val currentFlag = AtomicBoolean(true)
        val cache = createArtifactCache(MemoryKv(), "env-1", isCurrent = { currentFlag.get() })
        val rec = sampleArtifact("art-1", 1)
        val detail = ArtifactDetail(rec, listOf(sampleVersion("art-1", 1)))
        val createGate = CompletableDeferred<HostCallResult<ArtifactWrite>>()

        val host = object : GoatRichContentHost, ArtifactParityHost {
            override suspend fun getArtifact(environmentId: String, artifactId: String) = HostCallResult.Success(detail)
            override suspend fun readArtifactText(environmentId: String, artifactId: String, version: Int) = HostCallResult.Success(ArtifactText(rec, sampleVersion("art-1", 1), "body"))
            override suspend fun setArtifactPinned(environmentId: String, artifactId: String, version: Int, pinned: Boolean): HostCallResult<ArtifactDetail> = throw IllegalStateException("pin boom")
            override suspend fun renameArtifact(environmentId: String, artifactId: String, title: String): HostCallResult<ArtifactDetail> = throw IllegalStateException("rename boom")
            override suspend fun setArtifactStarred(environmentId: String, artifactId: String, starred: Boolean): HostCallResult<ArtifactDetail> = throw IllegalStateException("star boom")
            override suspend fun deleteArtifact(environmentId: String, artifactId: String, expectedVersion: Int): HostCallResult<ArtifactDeleted> = throw IllegalStateException("delete boom")
            override suspend fun restoreArtifactVersion(environmentId: String, artifactId: String, version: Int, expectedVersion: Int): HostCallResult<ArtifactWrite> = throw IllegalStateException("restore boom")
            override suspend fun createArtifact(environmentId: String, title: String, kind: String, text: String, threadId: String?, projectId: String?) = createGate.await()
            override suspend fun updateArtifact(environmentId: String, artifactId: String, expectedVersion: Int, text: String): HostCallResult<ArtifactWrite> = throw IllegalStateException("update boom")
            override suspend fun promoteArtifact(environmentId: String, threadId: String, path: String, title: String?, kind: String?): HostCallResult<ArtifactWrite> = throw IllegalStateException("promote boom")
            override suspend fun saveArtifactToWorkspace(environmentId: String, artifactId: String, version: Int, threadId: String, path: String, overwrite: Boolean) = HostCallResult.Failure(HostCallError(code = "local_ui_only"))
        }

        val controller = ArtifactsController(host, "env-1", cache, this, StubArtifactStrings, dispatcher)
        controller.openArtifact(rec, connected = true); advanceUntilIdle()

        controller.togglePin(1, true); advanceUntilIdle()
        assertFalse("pinBusy must clear in finally", controller.uiState.value.viewer?.pinBusy == true)

        controller.openRename(); controller.setRenameValue("New Title"); controller.performRename(); advanceUntilIdle()
        assertFalse("actionBusy must clear after rename throw", controller.uiState.value.actionBusy)

        controller.performStar(); advanceUntilIdle()
        assertFalse("actionBusy must clear after star throw", controller.uiState.value.actionBusy)

        controller.performDelete(); advanceUntilIdle()
        assertFalse("actionBusy must clear after delete throw", controller.uiState.value.actionBusy)

        controller.performRestore(1, true); advanceUntilIdle()
        assertFalse("actionBusy must clear after restore throw", controller.uiState.value.actionBusy)

        controller.promoteArtifact("t1", "README.md"); advanceUntilIdle()
        assertFalse("actionBusy must clear after promote throw", controller.uiState.value.actionBusy)

        controller.createArtifact("Draft", "markdown", "hello"); runCurrent()
        assertTrue(controller.uiState.value.actionBusy)
        currentFlag.set(false)
        createGate.complete(HostCallResult.Failure(HostCallError(code = "local_ui_only", message = "Desktop only")))
        advanceUntilIdle()
        assertFalse("actionBusy must clear even when cache.current() turns false", controller.uiState.value.actionBusy)

        // P1-2: refreshList() bumping openSeq while a mutation is in flight must clear actionBusy immediately.
        currentFlag.set(true)
        val refreshGate = CompletableDeferred<HostCallResult<ArtifactWrite>>()
        val refreshHost = object : GoatRichContentHost, ArtifactParityHost {
            override suspend fun listArtifacts(environmentId: String) = HostCallResult.Success(ArtifactListRead(listOf(rec), complete = true))
            override suspend fun createArtifact(environmentId: String, title: String, kind: String, text: String, threadId: String?, projectId: String?) = refreshGate.await()
            override suspend fun updateArtifact(environmentId: String, artifactId: String, expectedVersion: Int, text: String) = HostCallResult.Failure(HostCallError(code = "not_attached"))
            override suspend fun promoteArtifact(environmentId: String, threadId: String, path: String, title: String?, kind: String?) = HostCallResult.Failure(HostCallError(code = "not_attached"))
            override suspend fun saveArtifactToWorkspace(environmentId: String, artifactId: String, version: Int, threadId: String, path: String, overwrite: Boolean) = HostCallResult.Failure(HostCallError(code = "local_ui_only"))
        }
        val refreshCtrl = ArtifactsController(refreshHost, "env-1", cache, this, StubArtifactStrings, dispatcher)
        refreshCtrl.createArtifact("Draft2", "markdown", "hi"); runCurrent()
        assertTrue(refreshCtrl.uiState.value.actionBusy)
        refreshCtrl.refreshList(connected = true); advanceUntilIdle()
        assertFalse("refreshList must clear actionBusy when bumping openSeq", refreshCtrl.uiState.value.actionBusy)
        refreshGate.complete(HostCallResult.Failure(HostCallError(code = "internal")))
        advanceUntilIdle()
        assertFalse(refreshCtrl.uiState.value.actionBusy)
    }

    // ---- P1: PullRequestDetailViewModel try/finally clearing loading/busy flags ----

    @Test
    fun p1_pullRequestDetailViewModel_clearsLoadingAndBusyFlagsInFinally() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val vmScope = CoroutineScope(SupervisorJob() + dispatcher).also { extraScopes += it }
        val base = previewClientWithOfflineMachine()
        var abort = false
        val failingClient = object : GoatCoreClient by base {
            override suspend fun invalidatePullRequests(environmentId: String, ref: PullRequestRef?) =
                if (abort) throw CancellationException("refresh aborted") else base.invalidatePullRequests(environmentId, ref)
            override suspend fun runPullRequestAction(input: PullRequestActionInput) =
                if (abort) throw CancellationException("action aborted") else base.runPullRequestAction(input)
            override suspend fun updatePullRequest(input: PullRequestUpdateInput) =
                if (abort) throw CancellationException("update aborted") else base.updatePullRequest(input)
            override suspend fun setPullRequestReaction(input: PullRequestReactionInput) =
                if (abort) throw CancellationException("reaction aborted") else base.setPullRequestReaction(input)
        }
        val target = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)
        val vm = PullRequestDetailViewModel(target, failingClient, ThreadDraftStore(), vmScope, dispatcher)
        advanceUntilIdle()
        assertNotNull(vm.state.value.detail)

        abort = true
        vm.refresh(); advanceUntilIdle()
        assertFalse("isRefreshing must clear in finally", vm.state.value.isRefreshing)

        vm.performAction(PullRequestAction.CLOSE); advanceUntilIdle()
        assertFalse("actionBusy must clear in finally", vm.state.value.actionBusy)

        vm.requestConfirmMerge(PullRequestAction.MERGE, PullRequestMergeMethod.SQUASH)
        vm.confirmPendingAction(); advanceUntilIdle()
        assertFalse("mergeBusy must clear in finally", vm.state.value.mergeBusy)

        vm.toggleMaintainerEdits(); advanceUntilIdle()
        assertFalse("maintainerEditsSaving must clear in finally", vm.state.value.maintainerEditsSaving)

        vm.toggleReaction(PullRequestReactionContent.THUMBS_UP, reacted = true); advanceUntilIdle()
        assertTrue("pendingReactions must revert in finally", vm.state.value.pendingReactions.isEmpty())
    }

    // ---- P1: LiveDevicePreviewSource retryLoad restarts pollJob after initial unavailable ----

    @Test
    fun p1_liveDevicePreviewSource_retryLoadRestartsPollJobAndDeliversFrames() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        var available = false
        val pngHeader = byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0x0D, 0x49, 0x48, 0x44, 0x52, 0, 0, 0, 0x64, 0, 0, 0, 0xC8.toByte())
        val fakeClient = object : GoatCoreClient by PreviewGoatCoreClient(), LiveViewHostRpc {
            override val liveViewDispatcher: CoroutineDispatcher = dispatcher
            override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?) = CoreValueResult.Success("{}")
            override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
            override suspend fun performDeviceHttpGet(environmentId: String?, path: String) =
                if (!available) CoreValueResult.Failure("404 not mounted", isUnavailable = true)
                else CoreValueResult.Success("""{"devices":[{"hostId":"local","deviceId":"sim-1","platform":"ios","name":"iPhone 17"}]}""")
            override suspend fun fetchDeviceHttpBytes(environmentId: String?, path: String) = CoreValueResult.Success(pngHeader to "image/png")
        }

        val deviceSource = liveWave11FServices(fakeClient).devicePreviewSource!!
        val vm = DevicePreviewViewModel(client = deviceSource.client, threadId = "hub-1::thr-1")
        val handle = deviceSource.connect("hub-1::thr-1", vm)
        runCurrent()
        assertNull(deviceSource.devices.value); assertNotNull(deviceSource.loadError.value)

        available = true
        deviceSource.retryLoad()
        runCurrent()
        assertEquals(1, vm.uiState.value.previews.size)
        assertNotNull("retryLoad must restart screenshot pollJob", vm.uiState.value.frame)
        assertEquals(100, vm.uiState.value.frameWidth)
        assertEquals(200, vm.uiState.value.frameHeight)
        handle.close()
    }

    // ---- P1: LiveRemoteBrowserSource mid-session disconnect/reconnect re-subscribes ----

    @Test
    fun p1_liveRemoteBrowserSource_resubscribesAfterMidSessionDisconnectAndReconnect() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        fun ws(online: Boolean) = WorkspaceSnapshot(
            connectionState = if (online) CoreConnectionState.Connected("hub-1", "Mac Studio", "LAN", ConnectionRouteKind.DIRECT_LAN) else CoreConnectionState.Disconnected,
            activeEnvironmentName = "Mac Studio", accountInitial = "J", needsYouCount = 0,
            bots = emptyList(), threads = emptyList(), inboxItems = emptyList(), librarySections = emptyList(),
            hosts = listOf(HostConnectionSummary("hub-1", "Mac Studio", if (online) ConnectionRouteKind.DIRECT_LAN else ConnectionRouteKind.OFFLINE, "lan", isActive = true, isOnline = online)),
        )
        val workspaceFlow = MutableStateFlow(ws(online = true))
        val subCounter = AtomicInteger(0)
        val listeners = ConcurrentHashMap<String, (JSONObject) -> Unit>()
        val subscribedIds = CopyOnWriteArrayList<String>()
        val running = LinkedHashMap<String, String>()
        var hasSocket = true
        var onSubscribe = {}

        val fakeClient = object : GoatCoreClient by PreviewGoatCoreClient(), LiveViewHostRpc {
            override val workspace: StateFlow<WorkspaceSnapshot> = workspaceFlow
            override val liveViewDispatcher: CoroutineDispatcher = dispatcher
            override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?) = CoreValueResult.Success("{}")
            override fun subscribeLiveViewTopicWithId(scopeId: String, environmentId: String?, topic: String, params: JSONObject?): String? {
                if (!workspaceFlow.value.hosts.first().isOnline || !hasSocket) return null
                onSubscribe()
                return "sub-${subCounter.incrementAndGet()}".also { subscribedIds.add(it); running[it] = params!!.optString("tabId") }
            }
            override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) { running.remove(subId) }
            override fun registerPreviewFrameListener(subId: String, listener: (JSONObject) -> Unit): AutoCloseable {
                listeners[subId] = listener
                return AutoCloseable { listeners.remove(subId) }
            }
        }

        val browserSource = liveWave11FServices(fakeClient).remoteBrowserSource!!
        var onClock = {}
        val control = RemoteBrowserControlState("hub-1::thr-1", RemoteBrowserSurface.BROWSER, "tab-1", RemoteBrowserController.NONE, false)
        val vm = RemoteBrowserViewModel(browserSource.client, control, nowMs = { onClock(); 0L })
        val handle = browserSource.connect("hub-1::thr-1", vm)
        assertEquals(listOf("sub-1"), subscribedIds)

        workspaceFlow.value = ws(online = false)
        assertEquals("disconnected", vm.uiState.value.unavailableReason)

        workspaceFlow.value = ws(online = true)
        assertEquals("Mid-session reconnect must establish a fresh preview subscription", listOf("sub-1", "sub-2"), subscribedIds)
        fun frame(seq: Long) = JSONObject().put("event", JSONObject().put("type", "frame").put("seq", seq).put("width", 640).put("height", 360).put("mime", "image/jpeg").put("data", "AQIDBA=="))
        fun unavailable(reason: String) = JSONObject().put("event", JSONObject().put("type", "unavailable").put("reason", reason))
        listeners.getValue("sub-2")(frame(7L))
        assertEquals(7L, vm.uiState.value.frame?.seq)
        assertNull(vm.uiState.value.unavailableReason)

        try { // An open view without a stream asks for one again and again, so it has to close also when this fails.
            // The socket goes and another comes, so fast that the machine never shows as away.
            hasSocket = false
            val old = listeners.getValue("sub-2")
            old(unavailable("disconnected"))
            runCurrent()
            assertTrue(running.isEmpty())
            // What the old stream was still working on comes to nothing, before the next stream is there and after.
            fun shown() = vm.uiState.value.run { frame?.seq to unavailableReason }
            fun late(expected: Pair<Long?, String?>) = listOf(frame(8L), unavailable("privacy_curtain"), unavailable("disconnected")).forEach {
                old(it)
                runCurrent()
                assertEquals("$it", expected, shown())
            }
            late(null to "disconnected")
            hasSocket = true
            advanceTimeBy(1_100)
            late(null to "disconnected")
            listeners.getValue("sub-3")(frame(9L))
            late(9L to null)
            assertEquals(mapOf("sub-3" to "tab-1"), running)
            // The person picks another tab while the stream of this one is asked for again.
            vm.onTabs(listOf("tab-1", "tab-2").map { RemoteBrowserTab(it, RemoteBrowserTabOwner.AGENT) }, ownersReady = true)
            onSubscribe = { onSubscribe = {}; vm.selectTab("tab-2") }
            listeners.getValue("sub-3")(unavailable("disconnected"))
            runCurrent()
            assertEquals(mapOf("sub-5" to "tab-2"), running)
            // Or while a picture of this one is on its way into the view.
            onClock = { onClock = {}; vm.selectTab("tab-1") }
            listeners.getValue("sub-5")(frame(10L))
            assertEquals("tab-1" to null, vm.uiState.value.run { selectedTabId to frame })
        } finally {
            handle.close()
        }
        assertTrue(running.isEmpty())
        // Back from the background, the newest tab can be another one than the one in the last picture.
        val newest = RemoteBrowserViewModel(browserSource.client, control.copy(tabId = null)).apply { onFrame(RemoteBrowserFrame.Image(1L, 640, 360, bytes = byteArrayOf(1))) }
        val streams = List(2) {
            browserSource.connect("hub-1::thr-1", newest).use {
                assertNull(newest.uiState.value.frame)
                listeners.getValue(running.keys.single())(frame(1L))
                newest.uiState.value.frame!!.stream
            }
        }
        assertEquals("a picture of the first is not taken for one of the second", 2, streams.toSet().size)
    }

    // ---- P1: PairingPenFlow Android-accurate clipboard copy ----

    @Test
    fun p1_pairingPenFlow_pasteNotPastedCopyUsesAndroidCopyNotIos() {
        assertFalse("Copy must not mention iOS: $PASTE_NOT_PASTED_COPY", PASTE_NOT_PASTED_COPY.contains("iOS", ignoreCase = true))
        assertFalse("Copy must not mention Allow Paste: $PASTE_NOT_PASTED_COPY", PASTE_NOT_PASTED_COPY.contains("Allow Paste", ignoreCase = true))
        assertTrue("Copy must guide user to Advanced fallback", PASTE_NOT_PASTED_COPY.contains("Advanced"))
    }
}
