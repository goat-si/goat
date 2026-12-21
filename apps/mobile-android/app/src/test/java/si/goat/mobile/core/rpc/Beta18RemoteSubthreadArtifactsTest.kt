package si.goat.mobile.core.rpc

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.FakeNativeClientBridge
import si.goat.mobile.core.auth.ClientCacheSummary
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.media.HostCallError
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.storage.CutoverPairedMachineRecord
import si.goat.mobile.core.storage.CutoverPairedMachineStore
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.threads.LiveThreadModels
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog
import java.util.concurrent.ConcurrentHashMap

/**
 * Red-first regression suite for Android Beta .18 Lane AND-18D (`seq 786`):
 * - [AND P0-7] Remote subthreads absent from `workspaceFlow.threads` hydrate real `title`,
 *   `environmentName`, `projectName`, and `modelSelection` from `read_page` (including `checkpoint`
 *   cards), never fall back to Hub's `activeEnvironmentName` or Hub `Pi default` catalog, and send
 *   `subscribe_providers { machine }` for active remote fleet peer machines.
 * - [AND P0-1] Remote artifact reads & writes route via Hub transport + `machine` instead of
 *   refusing remote writes in `LiveGoatRichContentArtifacts.directArtifactRpc`.
 * - [AND P0-2] `LiveGoatCoreClientCardsStore` resolves Hub-relayed remote peer cards in
 *   `cardsByEnv` for `updateCardFromThreadEvents` and `applyNotificationDismissedToCard`.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta18RemoteSubthreadArtifactsTest {

    @After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper())
            .idleFor(java.time.Duration.ofMillis(16))
    }

    private class InMemorySecretStore : SecureSecretStore {
        private val data = LinkedHashMap<String, String>()
        override fun contains(key: String) = key in data
        override fun getString(key: String) = data[key]
        override fun putString(key: String, value: String): Boolean {
            data[key] = value
            return true
        }
        override fun remove(key: String) = data.remove(key) != null
    }

    private fun attachHubWithRemotePeer(
        bridge: FakeNativeClientBridge,
        dispatcher: kotlinx.coroutines.CoroutineDispatcher,
        seedHubProviders: Boolean = true,
        seedFleetPeer: Boolean = true,
        seedRemoteCard: Boolean = false,
    ): Pair<LiveGoatCoreClient, String> {
        val store = InMemorySecretStore()
        CutoverPairedMachineStore(store).savePairedMachines(
            listOf(
                CutoverPairedMachineRecord(
                    environmentId = HUB_ENV,
                    label = HUB_NAME,
                    nodeId = "pennode".padEnd(26, 'a'),
                    remoteNoisePubB64 = "a".repeat(43),
                    deviceId = "dev-$HUB_ENV",
                    relays = listOf("wss://relay.example.com"),
                    direct = emptyList(),
                    routeKind = ConnectionRouteKind.PEN_RELAY,
                    phoneKeyRef = null,
                ),
            ),
        )
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
        )
        val socketId = bridge.openedManagedSockets.lastOrNull { it.first == HUB_ENV }?.second?.socketId
            ?: "pen-$HUB_ENV-1"
        bridge.emitChange(
            NativeClientChange(
                revision = 1L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = HUB_ENV,
                socketId = socketId,
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "phone_hello")
                .put("environmentId", HUB_ENV)
                .put("label", HUB_NAME)
                .toString(),
        )
        if (seedHubProviders) {
            bridge.emitInboundFrame(
                HUB_ENV,
                socketId,
                JSONObject()
                    .put("type", "providers")
                    .put(
                        "providers",
                        JSONArray().put(
                            JSONObject()
                                .put("instanceId", "pi")
                                .put("driver", "pi")
                                .put("displayName", "Pi")
                                .put(
                                    "models",
                                    JSONArray().put(
                                        JSONObject()
                                            .put("slug", "pi-default")
                                            .put("name", "Pi default"),
                                    ),
                                ),
                        ),
                    )
                    .toString(),
            )
        }
        if (seedFleetPeer) {
            bridge.emitInboundFrame(
                HUB_ENV,
                socketId,
                JSONObject()
                    .put("type", "fleet_summary")
                    .put("subId", "sub-fleet-summary")
                    .put("seq", 1)
                    .put(
                        "machines",
                        JSONArray().put(
                            JSONObject()
                                .put("machine", JSONObject().put("nodeId", REMOTE_NODE).put("name", REMOTE_NAME))
                                .put("state", "online")
                                .put("running", 1),
                        ),
                    )
                    .toString(),
            )
        }
        if (seedRemoteCard) {
            bridge.emitInboundFrame(
                HUB_ENV,
                socketId,
                JSONObject()
                    .put("type", "card_changed")
                    .put(
                        "card",
                        JSONObject()
                            .put("id", REMOTE_THREAD_ID)
                            .put("title", "Remote Relayed Task")
                            .put("status", "running")
                            .put("activeRunId", "run-remote-1")
                            .put("openAsks", 2)
                            .put("unread", true)
                            .put("latestAnswerExcerpt", "Old preview")
                            .put("machine", JSONObject().put("nodeId", REMOTE_NODE).put("name", REMOTE_NAME)),
                    )
                    .toString(),
            )
        }
        return client to socketId
    }

    // -------------------------------------------------------------------------
    // [AND P0-7] Remote Subthread Real Title, Machine Name, Model/Provider & subscribe_providers { machine }
    // -------------------------------------------------------------------------

    @Test
    fun p0_7_remoteSubthreadAbsentFromWorkspaceHydratesRealTitleMachineModelAndSubscribesProviders() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                LiveGoatCoreClient.METHOD_READ_PAGE -> true to JSONObject()
                    .put(
                        "lines",
                        JSONArray()
                            .put(
                                JSONObject()
                                    .put("seq", 1L)
                                    .put("type", "thread.created")
                                    .put("title", "Initial Linux Subthread")
                                    .put("workspace", JSONObject().put("workspaceRoot", "/srv/kernel-repo"))
                                    .put(
                                        "engine",
                                        JSONObject()
                                            .put("interactionMode", "default")
                                            .put(
                                                "modelSelection",
                                                JSONObject()
                                                    .put("instanceId", "codex")
                                                    .put("model", "gpt-6.1-terra")
                                                    .put(
                                                        "options",
                                                        JSONArray().put(
                                                            JSONObject().put("id", "reasoningEffort").put("value", "high"),
                                                        ),
                                                    ),
                                            ),
                                    ),
                            )
                            .put(
                                JSONObject()
                                    .put("seq", 2L)
                                    .put("type", "thread.changed")
                                    .put("title", "Fix Linux Kernel Panic"),
                            )
                            .put(
                                JSONObject()
                                    .put("seq", 3L)
                                    .put("type", "item.completed")
                                    .put(
                                        "item",
                                        JSONObject()
                                            .put("id", "msg-remote-1")
                                            .put("type", "assistant_message")
                                            .put("text", "Kernel patch applied."),
                                    ),
                            ),
                    )
                    .toString()
                else -> true to "{}"
            }
        }
        val (client, socketId) = attachHubWithRemotePeer(bridge, dispatcher, seedRemoteCard = false)
        runCurrent()

        // Confirm subthread is NOT in workspaceFlow.threads before opening.
        val subthreadId = "$REMOTE_NODE::thr-sub-99"
        assertTrue(client.workspace.value.threads.none { it.id == subthreadId })

        val flow = client.observeThread(subthreadId)
        runCurrent()

        val snap = flow.value
        assertNotNull("Observed remote subthread snapshot must exist", snap)
        assertEquals("Remote subthread title must hydrate from read_page, not fall back to 'Thread'", "Fix Linux Kernel Panic", snap!!.title)
        assertEquals("Remote subthread machine name must resolve to remote peer, not Hub", REMOTE_NAME, snap.environmentName)
        assertEquals("kernel-repo", snap.projectName)
        assertEquals("gpt-6.1-terra", snap.composerSelection.modelId)
        assertEquals("codex", snap.composerSelection.providerInstanceId)
        assertEquals("High", snap.composerSelection.effort)
        assertTrue(
            "Remote subthread availableModels must NOT fall back to Hub 'Pi default' catalog",
            snap.availableModels.none { it.id == "pi-default" },
        )

        // Must have sent subscribe_providers { machine: { nodeId: REMOTE_NODE, name: REMOTE_NAME } } over HUB_ENV.
        val remoteProviderSubs = bridge.sentSubscriptions.filter { sub ->
            sub.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_PROVIDERS &&
                sub.environmentId == HUB_ENV &&
                sub.paramsJson?.let { raw ->
                    val m = JSONObject(raw).optJSONObject("machine")
                    m?.optString("nodeId") == REMOTE_NODE
                } == true
        }
        assertEquals("Must send subscribe_providers { machine } once for active remote peer", 1, remoteProviderSubs.size)
        val subMachine = JSONObject(remoteProviderSubs.single().paramsJson!!).getJSONObject("machine")
        assertEquals(REMOTE_NAME, subMachine.getString("name"))

        // Opening a second subthread on the same remote peer must NOT spam duplicate subscribe_providers.
        client.observeThread("$REMOTE_NODE::thr-sub-100")
        runCurrent()
        val remoteProviderSubsAfterSecond = bridge.sentSubscriptions.filter { sub ->
            sub.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_PROVIDERS &&
                sub.paramsJson?.contains(REMOTE_NODE) == true
        }
        assertEquals("subscribe_providers { machine } must deduplicate per socket+peer", 1, remoteProviderSubsAfterSecond.size)

        // Now deliver remote HostFrame::Providers with machine.nodeId == REMOTE_NODE.
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "providers")
                .put("machine", JSONObject().put("nodeId", REMOTE_NODE).put("name", REMOTE_NAME))
                .put(
                    "providers",
                    JSONArray().put(
                        JSONObject()
                            .put("instanceId", "codex")
                            .put("driver", "codex")
                            .put("displayName", "Codex")
                            .put(
                                "models",
                                JSONArray().put(
                                    JSONObject()
                                        .put("slug", "gpt-6.1-terra")
                                        .put("label", "GPT-6.1 Terra")
                                        .put("capabilities", JSONObject().put("supportsReasoning", true)),
                                ),
                            ),
                    ),
                )
                .toString(),
        )
        runCurrent()

        val hydrated = flow.value!!
        assertEquals("Remote peer catalog must populate availableModels", listOf("gpt-6.1-terra"), hydrated.availableModels.map { it.id })
        assertEquals("GPT-6.1 Terra", hydrated.availableModels.single().label)
        assertTrue("Reasoning efforts must be populated from remote catalog", hydrated.availableModels.single().efforts.isNotEmpty())
        assertEquals("Model label must resolve from remote peer catalog", "GPT-6.1 Terra", hydrated.modelLabel)
        assertEquals("GPT-6.1 Terra", hydrated.composerSelection.modelLabel)
    }

    @Test
    fun p0_7_remoteSubthreadHydratesTitleMachineAndModelFromCheckpointCard() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                LiveGoatCoreClient.METHOD_READ_PAGE -> true to JSONObject()
                    .put(
                        "lines",
                        JSONArray()
                            .put(
                                JSONObject()
                                    .put("seq", 120L)
                                    .put("type", "checkpoint")
                                    .put(
                                        "card",
                                        JSONObject()
                                            .put("id", "thr-sub-cp")
                                            .put("title", "Long Remote Subthread")
                                            .put("projectName", "goat-linux")
                                            .put("appliedSeq", 120L)
                                            .put("machine", JSONObject().put("nodeId", REMOTE_NODE).put("name", REMOTE_NAME))
                                            .put(
                                                "engine",
                                                JSONObject()
                                                    .put("interactionMode", "plan")
                                                    .put(
                                                        "modelSelection",
                                                        JSONObject()
                                                            .put("instanceId", "claude")
                                                            .put("model", "claude-opus-4"),
                                                    ),
                                            ),
                                    ),
                            )
                            .put(
                                JSONObject()
                                    .put("seq", 121L)
                                    .put("type", "item.completed")
                                    .put(
                                        "item",
                                        JSONObject()
                                            .put("id", "msg-cp-1")
                                            .put("type", "assistant_message")
                                            .put("text", "Resumed after checkpoint."),
                                    ),
                            ),
                    )
                    .toString()
                else -> true to "{}"
            }
        }
        val (client, _) = attachHubWithRemotePeer(bridge, dispatcher, seedFleetPeer = false, seedRemoteCard = false)
        // Seed only a remote card for a DIFFERENT thread so REMOTE_NODE routes via HUB_ENV, while thr-sub-cp is absent.
        bridge.emitInboundFrame(
            HUB_ENV,
            bridge.openedManagedSockets.last().second.socketId,
            JSONObject()
                .put("type", "card_changed")
                .put(
                    "card",
                    JSONObject()
                        .put("id", "thr-other-1")
                        .put("title", "Other Remote Thread")
                        .put("machine", JSONObject().put("nodeId", REMOTE_NODE).put("name", REMOTE_NAME)),
                )
                .toString(),
        )
        runCurrent()

        val flow = client.observeThread("$REMOTE_NODE::thr-sub-cp")
        runCurrent()

        val snap = flow.value!!
        assertEquals("Long Remote Subthread", snap.title)
        assertEquals(REMOTE_NAME, snap.environmentName)
        assertEquals("goat-linux", snap.projectName)
        assertEquals("claude-opus-4", snap.composerSelection.modelId)
        assertEquals("claude", snap.composerSelection.providerInstanceId)
        assertEquals("Plan", snap.composerSelection.mode)
    }

    @Test
    fun p0_7_defaultThreadSnapshotNeverFallsBackToHubNameForUnknownRemoteEnv() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val (client, _) = attachHubWithRemotePeer(bridge, dispatcher, seedFleetPeer = false, seedRemoteCard = false)
        runCurrent()

        val snap = client.runtime.defaultThreadSnapshot("node-macbookpro2::thr-sub-404")
        assertEquals(
            "Unknown remote env must NOT fall back to Hub's activeEnvironmentName",
            "node-macbookpro2",
            snap.environmentName,
        )
        assertTrue(snap.availableModels.isEmpty())
    }

    @Test
    fun p0_7_switchActiveHostAndReconnectSubscribeRemoteProvidersAndParseReasoningOptions() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val (client, socketId) = attachHubWithRemotePeer(bridge, dispatcher)
        runCurrent()

        client.switchActiveHost(REMOTE_NODE)
        runCurrent()
        val subsFirst = bridge.sentSubscriptions.filter { sub ->
            sub.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_PROVIDERS &&
                sub.paramsJson?.contains(REMOTE_NODE) == true
        }
        assertEquals("switchActiveHost to remote peer must send subscribe_providers { machine }", 1, subsFirst.size)

        // Emit providers frame using canonical `goat2-contracts` `capabilities.optionDescriptors[].options[]`
        // (omitting `supportsReasoning`) AND legacy `options[].values[]`.
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "providers")
                .put("machine", JSONObject().put("nodeId", REMOTE_NODE).put("name", REMOTE_NAME))
                .put(
                    "providers",
                    JSONArray().put(
                        JSONObject()
                            .put("instanceId", "claude")
                            .put("driver", "claude")
                            .put("displayName", "Claude")
                            .put(
                                "models",
                                JSONArray()
                                    .put(
                                        JSONObject()
                                            .put("slug", "claude-opus-5-5")
                                            .put("name", "Claude Opus 5.5")
                                            .put(
                                                "capabilities",
                                                JSONObject().put(
                                                    "optionDescriptors",
                                                    JSONArray()
                                                        .put(
                                                            JSONObject()
                                                                .put("type", "select")
                                                                .put("id", "effort")
                                                                .put("label", "Effort")
                                                                .put("role", "reasoning")
                                                                .put(
                                                                    "options",
                                                                    JSONArray()
                                                                        .put(JSONObject().put("id", "high").put("label", "High").put("isDefault", true))
                                                                        .put(JSONObject().put("id", "max").put("label", "Max")),
                                                                ),
                                                        )
                                                        .put(
                                                            JSONObject()
                                                                .put("type", "boolean")
                                                                .put("id", "fastMode")
                                                                .put("label", "Fast mode"),
                                                        ),
                                                ),
                                            ),
                                    )
                                    .put(
                                        JSONObject()
                                            .put("id", "gemini-4-neon")
                                            .put("label", "Gemini Neon")
                                            .put(
                                                "options",
                                                JSONArray().put(
                                                    JSONObject()
                                                        .put("id", "thought_level")
                                                        .put("role", "reasoning")
                                                        .put("values", JSONArray().put("low").put("medium").put("high").put("xhigh")),
                                                ),
                                            ),
                                    ),
                            ),
                    ),
                )
                .toString(),
        )
        runCurrent()
        val models = client.runtime.frames.usageAndCatalog.availableModels(REMOTE_NODE)
        assertEquals(2, models.size)
        val opus = models.first { it.id == "claude-opus-5-5" }
        assertEquals("Claude Opus 5.5", opus.label)
        assertEquals(listOf("High", "Max"), opus.efforts)
        val neon = models.first { it.id == "gemini-4-neon" }
        assertEquals("Gemini Neon", neon.label)
        assertEquals(listOf("Low", "Medium", "High", "Xhigh"), neon.efforts)

        // Simulate disconnect + reconnect on a new socket; remote providers must re-subscribe cleanly ONCE
        // and subsequent remote thread opens on the reconnected socket must NOT send a duplicate.
        bridge.emitChange(
            NativeClientChange(
                revision = 2L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = HUB_ENV,
                socketId = socketId,
                attachmentEpoch = 1L,
                connected = false,
                closeCode = 1006,
            ),
        )
        runCurrent()
        client.didBecomeActive()
        runCurrent()
        val reconnectedSocket = bridge.openedManagedSockets.last { it.first == HUB_ENV }.second.socketId
        assertTrue("Reconnect must dial a fresh socket", reconnectedSocket != socketId)
        bridge.emitChange(
            NativeClientChange(
                revision = 3L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = HUB_ENV,
                socketId = reconnectedSocket,
                attachmentEpoch = 2L,
                connected = true,
            ),
        )
        runCurrent()
        val subsAfterReconnect = bridge.sentSubscriptions.filter { sub ->
            sub.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_PROVIDERS &&
                sub.paramsJson?.contains(REMOTE_NODE) == true
        }
        assertEquals("Reconnect must replay remote subscribe_providers { machine } exactly once", 2, subsAfterReconnect.size)

        // Opening another remote thread on the reconnected socket must NOT send a duplicate subscribe_providers.
        client.observeThread("$REMOTE_NODE::thr-sub-after-reconnect")
        runCurrent()
        val subsAfterObserve = bridge.sentSubscriptions.filter { sub ->
            sub.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_PROVIDERS &&
                sub.paramsJson?.contains(REMOTE_NODE) == true
        }
        assertEquals("Opening remote thread after reconnect replay must NOT duplicate subscribe_providers", 2, subsAfterObserve.size)
    }

    @Test
    fun p0_7_resyncPagePreservesHydratedFriendlyEnvNameAndIgnoresUnsequencedCheckpointModel() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        var pageCall = 0
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                LiveGoatCoreClient.METHOD_READ_PAGE -> {
                    pageCall += 1
                    val json = if (pageCall == 1) {
                        JSONObject()
                            .put("machine", JSONObject().put("nodeId", "node-macbookpro2").put("name", "MacBook Pro 2"))
                            .put(
                                "lines",
                                JSONArray().put(
                                    JSONObject()
                                        .put("seq", 50L)
                                        .put("type", "thread.created")
                                        .put("title", "MBP2 Task")
                                        .put(
                                            "engine",
                                            JSONObject().put(
                                                "modelSelection",
                                                JSONObject().put("instanceId", "codex").put("model", "gpt-6.1-terra"),
                                            ),
                                        ),
                                ),
                            )
                            .toString()
                    } else {
                        // Resync page with no top-level machine and an unsequenced stale checkpoint card (`seq=0, appliedSeq=0`).
                        JSONObject()
                            .put(
                                "lines",
                                JSONArray()
                                    .put(
                                        JSONObject()
                                            .put("seq", 0L)
                                            .put("type", "checkpoint")
                                            .put(
                                                "card",
                                                JSONObject()
                                                    .put("id", "thr-mbp2")
                                                    .put("appliedSeq", 0L)
                                                    .put(
                                                        "engine",
                                                        JSONObject().put(
                                                            "modelSelection",
                                                            JSONObject().put("instanceId", "pi").put("model", "stale-model"),
                                                        ),
                                                    ),
                                            ),
                                    )
                                    .put(
                                        JSONObject()
                                            .put("seq", 51L)
                                            .put("type", "item.completed")
                                            .put(
                                                "item",
                                                JSONObject()
                                                    .put("id", "msg-resync-1")
                                                    .put("type", "assistant_message")
                                                    .put("text", "Resynced message"),
                                            ),
                                    ),
                            )
                            .toString()
                    }
                    true to json
                }
                else -> true to "{}"
            }
        }
        val (client, socketId) = attachHubWithRemotePeer(bridge, dispatcher, seedFleetPeer = false, seedRemoteCard = false)
        // Register peer with raw nodeId as its initial fleet name so `read_page` routes via HUB_ENV
        // and page 1's friendly `machine.name` ("MacBook Pro 2") is tested against page 2's resync fallback.
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "fleet_summary")
                .put("subId", "sub-fleet-summary")
                .put("seq", 1)
                .put(
                    "machines",
                    JSONArray().put(
                        JSONObject()
                            .put("machine", JSONObject().put("nodeId", "node-macbookpro2").put("name", ""))
                            .put("state", "online")
                            .put("running", 1),
                    ),
                )
                .toString(),
        )
        runCurrent()

        val scoped = "node-macbookpro2::thr-mbp2"
        client.runtime.outboxSync.loadThreadPage(scoped)
        runCurrent()
        val first = client.observeThread(scoped).value!!
        assertEquals("MacBook Pro 2", first.environmentName)
        assertEquals("gpt-6.1-terra", first.composerSelection.modelId)

        // Second resync load must preserve friendly "MacBook Pro 2" and NOT overwrite live model with unsequenced checkpoint.
        client.runtime.outboxSync.loadThreadPage(scoped)
        runCurrent()
        val second = client.observeThread(scoped).value!!
        assertEquals("Resync page must preserve already-hydrated friendly machine name", "MacBook Pro 2", second.environmentName)
        assertEquals("Unsequenced checkpoint must not overwrite existing live model", "gpt-6.1-terra", second.composerSelection.modelId)
    }

    // -------------------------------------------------------------------------
    // [AND P0-1] Remote Artifact Reads & Writes Route via Hub + `machine`
    // -------------------------------------------------------------------------

    @Test
    fun p0_1_remoteArtifactReadsAndWritesRouteViaHubWithMachineAndPreserveDirectHub() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val sampleArtifact = JSONObject()
            .put("artifactId", "art_0123456789abcdef0123456789abcdef")
            .put("title", "Remote Spec")
            .put("kind", "markdown")
            .put("latestVersion", 2)
            .put("latestVersionId", "v2")
            .put("createdAtMs", 1_765_065_600_000L)
            .put("updatedAtMs", 1_765_065_660_000L)
        val sampleVersion = JSONObject()
            .put("artifactId", "art_0123456789abcdef0123456789abcdef")
            .put("version", 2)
            .put("versionId", "v2")
            .put("contentSha256", "sha256-v2")
            .put("rawBytes", 18)
            .put("pinned", false)
            .put("change", "updated")
            .put("createdAtMs", 1_765_065_660_000L)
        val writePayload = JSONObject()
            .put(
                "artifactWrite",
                JSONObject()
                    .put("artifact", sampleArtifact)
                    .put("version", sampleVersion)
                    .put("replayed", false),
            ).toString()
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "artifact_list" -> true to JSONObject()
                    .put("artifactList", JSONObject().put("artifacts", JSONArray().put(sampleArtifact)))
                    .toString()
                "artifact_read_text" -> true to JSONObject()
                    .put(
                        "artifactText",
                        JSONObject()
                            .put("artifact", sampleArtifact)
                            .put("version", sampleVersion)
                            .put("text", "# Remote Spec"),
                    ).toString()
                "artifact_create", "artifact_update", "artifact_promote" -> true to writePayload
                "artifact_save_to_workspace" -> true to JSONObject()
                    .put(
                        "artifactSaved",
                        JSONObject()
                            .put("artifactId", "art_0123456789abcdef0123456789abcdef")
                            .put("version", 2)
                            .put("path", "docs/spec.md")
                            .put("bytes", 18),
                    ).toString()
                else -> true to "{}"
            }
        }
        val (client, _) = attachHubWithRemotePeer(bridge, dispatcher)
        runCurrent()

        // 1. Remote read (`artifact_list` & `artifact_read_text`) routes via HUB_ENV with `machine`.
        val listed = client.listArtifacts(REMOTE_NODE)
        assertTrue("Remote listArtifacts must succeed: $listed", listed is HostCallResult.Success)
        val listRpc = bridge.sentRpcs.last { it.method == "artifact_list" }
        assertEquals(HUB_ENV, listRpc.environmentId)
        assertEquals(REMOTE_NODE, JSONObject(listRpc.paramsJson).getJSONObject("machine").getString("nodeId"))

        val readText = client.readArtifactText(REMOTE_NODE, "art_0123456789abcdef0123456789abcdef", 2)
        assertTrue("Remote readArtifactText must succeed: $readText", readText is HostCallResult.Success)
        val readRpc = bridge.sentRpcs.last { it.method == "artifact_read_text" }
        assertEquals(HUB_ENV, readRpc.environmentId)
        assertEquals(REMOTE_NODE, JSONObject(readRpc.paramsJson).getJSONObject("machine").getString("nodeId"))

        // 2. Remote writes (`artifact_create`, `artifact_update`, `artifact_promote`, `artifact_save_to_workspace`)
        //    MUST route via HUB_ENV with `machine` instead of refusing with `not_available`!
        val created = client.createArtifact(
            environmentId = REMOTE_NODE,
            title = "Remote Spec",
            kind = "markdown",
            text = "# Remote Spec",
            threadId = "$REMOTE_NODE::$REMOTE_THREAD_ID",
            projectId = "proj-linux",
        )
        assertTrue("Remote createArtifact must succeed: $created", created is HostCallResult.Success)
        val createRpc = bridge.sentRpcs.last { it.method == "artifact_create" }
        assertEquals(HUB_ENV, createRpc.environmentId)
        val createParams = JSONObject(createRpc.paramsJson)
        assertEquals(REMOTE_THREAD_ID, createParams.getString("threadId"))
        assertEquals(REMOTE_NODE, createParams.getJSONObject("machine").getString("nodeId"))
        assertEquals(REMOTE_NAME, createParams.getJSONObject("machine").getString("name"))

        val updated = client.updateArtifact(
            environmentId = REMOTE_NODE,
            artifactId = "art_0123456789abcdef0123456789abcdef",
            expectedVersion = 2,
            text = "# Remote Spec v3",
        )
        assertTrue("Remote updateArtifact must succeed: $updated", updated is HostCallResult.Success)
        val updateRpc = bridge.sentRpcs.last { it.method == "artifact_update" }
        assertEquals(HUB_ENV, updateRpc.environmentId)
        assertEquals(REMOTE_NODE, JSONObject(updateRpc.paramsJson).getJSONObject("machine").getString("nodeId"))

        val promoted = client.promoteArtifact(
            environmentId = REMOTE_NODE,
            threadId = "$REMOTE_NODE::$REMOTE_THREAD_ID",
            path = "docs/spec.md",
            title = "Remote Spec",
            kind = "markdown",
        )
        assertTrue("Remote promoteArtifact must succeed: $promoted", promoted is HostCallResult.Success)
        val promoteRpc = bridge.sentRpcs.last { it.method == "artifact_promote" }
        assertEquals(HUB_ENV, promoteRpc.environmentId)
        val promoteParams = JSONObject(promoteRpc.paramsJson)
        assertEquals(REMOTE_THREAD_ID, promoteParams.getString("threadId"))
        assertEquals(REMOTE_NODE, promoteParams.getJSONObject("machine").getString("nodeId"))

        val saved = client.saveArtifactToWorkspace(
            environmentId = REMOTE_NODE,
            artifactId = "art_0123456789abcdef0123456789abcdef",
            version = 2,
            threadId = "$REMOTE_NODE::$REMOTE_THREAD_ID",
            path = "docs/spec.md",
            overwrite = true,
        )
        assertTrue("Remote saveArtifactToWorkspace must succeed: $saved", saved is HostCallResult.Success)
        val saveRpc = bridge.sentRpcs.last { it.method == "artifact_save_to_workspace" }
        assertEquals(HUB_ENV, saveRpc.environmentId)
        val saveParams = JSONObject(saveRpc.paramsJson)
        assertEquals(REMOTE_THREAD_ID, saveParams.getString("threadId"))
        assertEquals(REMOTE_NODE, saveParams.getJSONObject("machine").getString("nodeId"))

        // 3. Direct Hub write omits `machine`.
        val directCreate = client.createArtifact(
            environmentId = HUB_ENV,
            title = "Hub Spec",
            kind = "markdown",
            text = "# Hub",
            threadId = "thr-hub-1",
            projectId = null,
        )
        assertTrue(directCreate is HostCallResult.Success)
        val directRpc = bridge.sentRpcs.last { it.method == "artifact_create" }
        assertEquals(HUB_ENV, directRpc.environmentId)
        assertFalse("Direct Hub artifact_create must omit machine", JSONObject(directRpc.paramsJson).has("machine"))

        // 4. Unreachable unknown peer fails closed with NOT_CONNECTED and sends zero RPCs.
        val beforeUnknown = bridge.sentRpcs.size
        val unknownRes = client.createArtifact(
            environmentId = "unknown-offline-peer",
            title = "Nope",
            kind = "markdown",
            text = "x",
            threadId = null,
            projectId = null,
        )
        assertTrue(unknownRes is HostCallResult.Failure)
        assertEquals(HostCallError.NOT_CONNECTED, (unknownRes as HostCallResult.Failure).error.code)
        assertEquals(beforeUnknown, bridge.sentRpcs.size)
    }

    // -------------------------------------------------------------------------
    // [AND P0-2] Relayed `cardsByEnv` Updates in `LiveGoatCoreClientCardsStore`
    // -------------------------------------------------------------------------

    @Test
    fun p0_2_relayedCardsByEnvUpdatesFromThreadEventsAndNotificationDismissed() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val (client, socketId) = attachHubWithRemotePeer(bridge, dispatcher, seedRemoteCard = true)
        runCurrent()

        val scopedRemoteId = "$REMOTE_NODE::$REMOTE_THREAD_ID"
        val initialCard = client.workspace.value.threads.firstOrNull { it.id == scopedRemoteId }
        assertNotNull("Relayed remote card must be present in workspace threads", initialCard)
        assertTrue(initialCard!!.isRunning)
        assertEquals("Old preview", initialCard.lastMessagePreview)
        assertEquals(2, initialCard.unreadCount)
        assertTrue(initialCard.needsAttention)

        // 1. Live `thread_event_batch` for the Hub-relayed remote thread must update the relayed card in `cardsByEnv[HUB_ENV]`.
        bridge.emitInboundFrame(
            HUB_ENV,
            socketId,
            JSONObject()
                .put("type", "thread_event_batch")
                .put("threadId", REMOTE_THREAD_ID)
                .put("machine", JSONObject().put("nodeId", REMOTE_NODE).put("name", REMOTE_NAME))
                .put(
                    "lines",
                    JSONArray()
                        .put(
                            JSONObject()
                                .put("seq", 10L)
                                .put("type", "item.completed")
                                .put("at", "2026-12-22T01:00:00Z")
                                .put(
                                    "item",
                                    JSONObject()
                                        .put("id", "msg-fin-1")
                                        .put("type", "assistant_message")
                                        .put("text", "Remote reply landed cleanly!"),
                                ),
                        )
                        .put(
                            JSONObject()
                                .put("seq", 11L)
                                .put("type", "run.finished")
                                .put("runId", "run-remote-1")
                                .put("at", "2026-12-22T01:00:01Z"),
                        ),
                )
                .toString(),
        )
        runCurrent()

        val afterThreadEvent = client.workspace.value.threads.first { it.id == scopedRemoteId }
        assertFalse("Relayed card must transition to not-running on remote run.finished", afterThreadEvent.isRunning)
        assertEquals(
            "Relayed card excerpt must update from remote assistant message",
            "Remote reply landed cleanly!",
            afterThreadEvent.lastMessagePreview,
        )

        // 2. Direct unit verification of `LiveGoatCoreClientCardsStore.applyNotificationDismissedToCard`
        //    on a Hub-relayed card bucket (`cardsByEnv[HUB_ENV]` when called with `REMOTE_NODE`).
        val wsFlow = MutableStateFlow(
            WorkspaceSnapshot(
                connectionState = CoreConnectionState.Disconnected,
                activeEnvironmentName = HUB_NAME,
                accountInitial = "G",
                needsYouCount = 0,
                bots = emptyList(),
                threads = emptyList(),
                inboxItems = emptyList(),
                librarySections = emptyList(),
                hosts = emptyList(),
                cacheSummary = ClientCacheSummary(),
            ),
        )
        val tFlows = ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>()
        val store = LiveGoatCoreClientCardsStore(
            workspaceFlow = wsFlow,
            threadFlows = tFlows,
            streamingDeltaFlows = ConcurrentHashMap(),
            latestSeqByThread = ConcurrentHashMap(),
            threadModels = LiveThreadModels(LiveGoatCoreClientUsageAndCatalog { 1_000L }, tFlows),
            onFleetUpdated = {},
            onCardsCaughtUpProvider = { null },
            onCardsCursorUpdatedProvider = { null },
            clockMs = { 1_000L },
            coalesceScope = null,
            cardsPublishDebounceMs = 0L,
            coalesceYieldOnly = true,
        )
        store.upsertCards(
            HUB_ENV,
            listOf(
                JSONObject()
                    .put("id", REMOTE_THREAD_ID)
                    .put("title", "Remote Relayed Task")
                    .put("openAsks", 2)
                    .put("unread", true)
                    .put("machine", JSONObject().put("nodeId", REMOTE_NODE).put("name", REMOTE_NAME)),
            ),
        )
        assertEquals(2, wsFlow.value.threads.single().unreadCount)
        assertTrue(wsFlow.value.threads.single().needsAttention)

        store.applyNotificationDismissedToCard(REMOTE_NODE, scopedRemoteId, reason = "thread_read", openAsks = 2)
        assertEquals("Relayed card unreadCount must clear on thread_read", 0, wsFlow.value.threads.single().unreadCount)

        store.applyNotificationDismissedToCard(REMOTE_NODE, scopedRemoteId, reason = "request_resolved", openAsks = 0)
        assertFalse("Relayed card needsAttention must clear on request_resolved", wsFlow.value.threads.single().needsAttention)
    }

    companion object {
        private const val HUB_ENV = "env-hub-1"
        private const val HUB_NAME = "Mac Studio"
        private const val REMOTE_NODE = "node-lidge"
        private const val REMOTE_NAME = "Lidge Linux"
        private const val REMOTE_THREAD_ID = "thr-remote-42"
    }
}
