package si.goat.mobile

import android.util.Base64
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.test.UnconfinedTestDispatcher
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
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowDialog
import org.robolectric.shadows.ShadowLooper
import java.io.File
import java.time.ZoneOffset
import java.util.Locale
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.NativeRpcOutboundFrame
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.parseBotModelSelectionJson
import si.goat.mobile.features.bots.chat.GoatBotChatScreen
import si.goat.mobile.features.bots.chat.GoatBotDeferredSwitchCopy
import si.goat.mobile.features.bots.chat.GoatBotDeferredSwitchState
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFilePreview
import si.goat.mobile.features.bots.chat.GoatBotFilesFilter
import si.goat.mobile.features.bots.chat.GoatBotFilesFormatting
import si.goat.mobile.features.bots.chat.GoatBotFilesLoadPhase
import si.goat.mobile.features.bots.chat.GoatBotFilesPeriod
import si.goat.mobile.features.bots.chat.GoatBotFindMatches
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotHomeTab
import si.goat.mobile.features.bots.chat.GoatBotLibraryFile
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.find.findExcerpt

/**
 * Verification suite for Android Beta .19 P0 Lane `AND-19C`:
 * - S1-P0-14: Bot `selectModel` descriptor options (`thought_level` / `Extra High`), generation-fenced
 *             `localModelOverride`, no mid-run `threadModels` mutation, and EN/KO deferred switch UX.
 * - S1-P1-17: Remote Hub bot `setRoutineEnabled`/`runRoutineNow` never hit local secondary + `resolveProposal`
 *             routes to direct Hub when connected (and fails closed otherwise).
 * - S2-P1-8:  Real Bot Files (`list_bot_artifacts` / `read_bot_artifact` + `artifact_list`/`artifact_get`
 *             real-size hydration + path-traversal guard + Home/Files tab UI & preview).
 * - S2-P1-11: Bot Chat Find multi-match per entry, excerpt, auto-focus, and Load earlier.
 * - S2-P1-13: BotChat Pull-to-Refresh on `GoatBotChatTranscript` + forced `read_page` refresh.
 */
@OptIn(ExperimentalCoroutinesApi::class, ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta19BotsDeferredFilesTest {

    private class InMemorySecretStore : SecureSecretStore {
        private val map = java.util.concurrent.ConcurrentHashMap<String, String>()
        override fun getString(key: String): String? = map[key]
        override fun putString(key: String, value: String): Boolean {
            map[key] = value
            return true
        }
        override fun remove(key: String): Boolean = map.remove(key) != null
        override fun contains(key: String): Boolean = map.containsKey(key)
    }

    private val mainDispatcher = UnconfinedTestDispatcher()

    @Before
    fun setUp() {
        Dispatchers.setMain(mainDispatcher)
    }

    @After
    fun tearDown() {
        ShadowLooper.idleMainLooper()
        Dispatchers.resetMain()
    }

    private fun idleFrames(count: Int = 6) {
        repeat(count) { ShadowLooper.idleMainLooper(32, TimeUnit.MILLISECONDS) }
    }

    private fun collectAllSemanticsNodes(activity: ComponentActivity): List<SemanticsNode> {
        val roots = LinkedHashSet<ViewRootForTest>()
        fun walk(view: View) {
            if (view is ViewRootForTest) roots.add(view)
            if (view is ViewGroup) {
                for (i in 0 until view.childCount) walk(view.getChildAt(i))
            }
        }
        walk(activity.window.decorView)
        ShadowDialog.getShownDialogs()
            .filter { it.isShowing }
            .mapNotNull { it.window?.decorView }
            .forEach(::walk)
        return roots.flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false) }
    }

    private fun extractTexts(nodes: List<SemanticsNode>): List<String> =
        nodes.mapNotNull { it.config.getOrNull(SemanticsProperties.Text)?.joinToString("") { s -> s.text } }

    private fun extractTestTags(nodes: List<SemanticsNode>): List<String> =
        nodes.mapNotNull { it.config.getOrNull(SemanticsProperties.TestTag) }

    private fun seedHosts(
        store: InMemorySecretStore,
        vararg hosts: Triple<String, String, List<String>>,
    ) {
        val arr = JSONArray()
        for ((envId, label, direct) in hosts) {
            arr.put(
                JSONObject()
                    .put("environmentId", envId)
                    .put("label", label)
                    .put("nodeId", "pen-node-$envId")
                    .put("remoteNoisePubB64", "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=")
                    .put("deviceId", "dev-$envId")
                    .put("relays", JSONArray().put("wss://relay.example.test"))
                    .put("direct", JSONArray(direct)),
            )
        }
        store.putString(LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS, arr.toString())
    }

    private fun connectHost(
        bridge: FakeNativeClientBridge,
        envId: String,
        socketId: String,
        epoch: Long = 1L,
        helloNodeId: String = envId,
        label: String = envId,
    ) {
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = envId,
                socketId = socketId,
                connected = true,
                attachmentEpoch = epoch,
                revision = epoch,
            ),
        )
        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject()
                .put("type", "phone_hello")
                .put("environmentId", helloNodeId)
                .put("label", label)
                .put("hello", JSONObject().put("nodeId", helloNodeId))
                .toString(),
        )
    }

    private fun providersFrameJson(): String = JSONObject()
        .put("type", "providers")
        .put(
            "providers",
            JSONArray()
                .put(
                    JSONObject()
                        .put("instanceId", "codex")
                        .put("driver", "codex")
                        .put("displayName", "Codex")
                        .put(
                            "probe",
                            JSONObject().put(
                                "models",
                                JSONArray().put(
                                    JSONObject()
                                        .put("slug", "gpt-5.4")
                                        .put("name", "GPT-5.4")
                                        .put(
                                            "capabilities",
                                            JSONObject().put(
                                                "optionDescriptors",
                                                JSONArray().put(
                                                    JSONObject()
                                                        .put("id", "reasoningEffort")
                                                        .put("role", "reasoning")
                                                        .put("type", "select")
                                                        .put(
                                                            "options",
                                                            JSONArray()
                                                                .put(JSONObject().put("id", "high").put("label", "High"))
                                                                .put(JSONObject().put("id", "xhigh").put("label", "Extra High")),
                                                        ),
                                                ),
                                            ),
                                        ),
                                ),
                            ),
                        ),
                )
                .put(
                    JSONObject()
                        .put("instanceId", "antigravity")
                        .put("driver", "antigravity")
                        .put("displayName", "Antigravity")
                        .put(
                            "probe",
                            JSONObject().put(
                                "models",
                                JSONArray()
                                    .put(
                                        JSONObject()
                                            .put("slug", "gemini-4-neon")
                                            .put("name", "Gemini 4 Neon")
                                            .put(
                                                "capabilities",
                                                JSONObject().put(
                                                    "optionDescriptors",
                                                    JSONArray().put(
                                                        JSONObject()
                                                            .put("id", "thought_level")
                                                            .put("role", "reasoning")
                                                            .put("type", "select")
                                                            .put(
                                                                "options",
                                                                JSONArray()
                                                                    .put(JSONObject().put("id", "medium").put("label", "Medium"))
                                                                    .put(JSONObject().put("id", "high").put("label", "High")),
                                                            ),
                                                    ),
                                                ),
                                            ),
                                    )
                                    .put(
                                        JSONObject()
                                            .put("slug", "gemini-fast-plain")
                                            .put("name", "Gemini Fast")
                                            .put("capabilities", JSONObject().put("optionDescriptors", JSONArray())),
                                    ),
                            ),
                        ),
                ),
        )
        .toString()

    private fun botChangedJson(
        botId: String = "goat",
        name: String = "GOAT Bot",
        sessionThreadId: String = "thr-bot-1",
        instanceId: String = "codex",
        model: String = "gpt-5.4",
        options: JSONArray? = null,
    ): String {
        val sel = JSONObject().put("instanceId", instanceId).put("model", model).apply {
            if (options != null) put("options", options)
        }
        return JSONObject()
            .put("type", "bot_changed")
            .put("subId", "sub-ws:cards")
            .put(
                "bot",
                JSONObject()
                    .put("botId", botId)
                    .put("role", "main")
                    .put("name", name)
                    .put("sessionThreadId", sessionThreadId)
                    .put("defaultModelSelection", sel),
            )
            .toString()
    }

    private fun readMainSource(relativePath: String): String {
        val candidates = listOf(
            File("app/src/main/java/si/goat/mobile/$relativePath"),
            File("src/main/java/si/goat/mobile/$relativePath"),
        )
        return candidates.firstOrNull { it.exists() }?.readText()
            ?: error("Missing main source: $relativePath")
    }

    // ---- S1-P0-14: Descriptor options, Extra High, generation-fenced override, deferred switch UX ----

    @Test
    fun s1p014_selectModelUsesDescriptorOptionsMapsExtraHighAndStripsUnsupported() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedHosts(store, Triple("env-hub", "Mac Studio", emptyList()))
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        runCurrent()

        connectHost(bridge, "env-hub", "pen-env-hub-1", helloNodeId = "env-hub", label = "Mac Studio")
        bridge.emitInboundFrame("env-hub", "pen-env-hub-1", providersFrameJson())
        bridge.emitInboundFrame("env-hub", "pen-env-hub-1", botChangedJson())
        bridge.emitInboundFrame(
            "env-hub",
            "pen-env-hub-1",
            JSONObject().put("type", "cards_caught_up").put("subId", "sub-ws:cards").toString(),
        )
        runCurrent()

        bridge.rpcResponder = { req ->
            when (req.method) {
                "update_bot" -> {
                    val body = JSONObject(req.paramsJson)
                    val sel = body.getJSONObject("defaultModelSelection")
                    true to JSONObject().put(
                        "bot",
                        JSONObject()
                            .put("botId", "goat")
                            .put("role", "main")
                            .put("name", "GOAT Bot")
                            .put("sessionThreadId", "thr-bot-1")
                            .put("defaultModelSelection", sel),
                    ).toString()
                }
                else -> true to "{}"
            }
        }

        val svc = client.goatBotFull("goat", "env-hub")
        assertTrue(svc.loadSnapshot() is M4CResult.Success)

        // 1. Codex "Extra High" maps to wire value "xhigh" and parses back as "Extra High".
        val codexRes = svc.selectModel(ComposerSelection(modelId = "gpt-5.4", effort = "Extra High", providerInstanceId = "codex"))
        assertTrue(codexRes is M4CResult.Success)
        val codexRpc = bridge.sentRpcs.last { it.method == "update_bot" }
        val codexOpts = JSONObject(codexRpc.paramsJson).getJSONObject("defaultModelSelection").optJSONArray("options")
        assertNotNull("Extra High must send reasoningEffort=xhigh", codexOpts)
        assertEquals("reasoningEffort", codexOpts!!.getJSONObject(0).getString("id"))
        assertEquals("xhigh", codexOpts.getJSONObject(0).getString("value"))
        assertEquals("Extra High", (codexRes as M4CResult.Success).value.selectedModel?.effort)

        // 2. Antigravity "High" uses descriptor option id "thought_level", NEVER hardcoded "reasoningEffort".
        val neonRes = svc.selectModel(ComposerSelection(modelId = "gemini-4-neon", effort = "High", providerInstanceId = "antigravity"))
        assertTrue(neonRes is M4CResult.Success)
        val neonRpc = bridge.sentRpcs.last { it.method == "update_bot" }
        val neonOpts = JSONObject(neonRpc.paramsJson).getJSONObject("defaultModelSelection").optJSONArray("options")
        assertNotNull("Antigravity must send thought_level=high", neonOpts)
        assertEquals("thought_level", neonOpts!!.getJSONObject(0).getString("id"))
        assertEquals("high", neonOpts.getJSONObject(0).getString("value"))
        assertEquals("High", (neonRes as M4CResult.Success).value.selectedModel?.effort)

        // 3. Antigravity with unsupported "Extra High" omits options so host explicit_pick never rejects.
        assertTrue(
            svc.selectModel(ComposerSelection(modelId = "gemini-4-neon", effort = "Extra High", providerInstanceId = "antigravity"))
                is M4CResult.Success,
        )
        val strippedRpc = bridge.sentRpcs.last { it.method == "update_bot" }
        val strippedOpts = JSONObject(strippedRpc.paramsJson).getJSONObject("defaultModelSelection").optJSONArray("options")
        assertTrue("Unsupported Extra High on Antigravity must be omitted", strippedOpts == null || strippedOpts.length() == 0)

        // 4. Non-reasoning model omits options cleanly.
        assertTrue(
            svc.selectModel(ComposerSelection(modelId = "gemini-fast-plain", effort = "High", providerInstanceId = "antigravity"))
                is M4CResult.Success,
        )
        val plainRpc = bridge.sentRpcs.last { it.method == "update_bot" }
        val plainOpts = JSONObject(plainRpc.paramsJson).getJSONObject("defaultModelSelection").optJSONArray("options")
        assertTrue("Non-reasoning model must omit options", plainOpts == null || plainOpts.length() == 0)

        // 5. parseBotModelSelectionJson parses both thought_level and xhigh -> "Extra High".
        val parsedThought = parseBotModelSelectionJson(
            JSONObject()
                .put("instanceId", "antigravity")
                .put("model", "gemini-4-neon")
                .put("options", JSONArray().put(JSONObject().put("id", "thought_level").put("value", "high")))
                .toString(),
        )
        assertEquals("High", parsedThought?.reasoningEffort)
        val parsedXhigh = parseBotModelSelectionJson(
            JSONObject()
                .put("instanceId", "codex")
                .put("model", "gpt-5.4")
                .put("options", JSONArray().put(JSONObject().put("id", "reasoningEffort").put("value", "xhigh")))
                .toString(),
        )
        assertEquals("Extra High", parsedXhigh?.reasoningEffort)
    }

    @Test
    fun s1p014_localModelOverrideIsGenerationFencedAndNeverLocksForever() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedHosts(store, Triple("env-hub", "Mac Studio", emptyList()))
        var nowMs = 1_700_000_000_000L
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher, clockMs = { nowMs })
        runCurrent()

        connectHost(bridge, "env-hub", "pen-env-hub-1", helloNodeId = "env-hub", label = "Mac Studio")
        bridge.emitInboundFrame("env-hub", "pen-env-hub-1", providersFrameJson())
        bridge.emitInboundFrame("env-hub", "pen-env-hub-1", botChangedJson(instanceId = "codex", model = "gpt-5.4"))
        bridge.emitInboundFrame(
            "env-hub",
            "pen-env-hub-1",
            JSONObject().put("type", "cards_caught_up").put("subId", "sub-ws:cards").toString(),
        )
        runCurrent()

        bridge.rpcResponder = { req ->
            when (req.method) {
                "update_bot" -> true to JSONObject().put(
                    "bot",
                    JSONObject()
                        .put("botId", "goat")
                        .put("role", "main")
                        .put("name", "GOAT Bot")
                        .put("sessionThreadId", "thr-bot-1")
                        .put(
                            "defaultModelSelection",
                            JSONObject().put("instanceId", "antigravity").put("model", "gemini-4-neon"),
                        ),
                ).toString()
                else -> true to "{}"
            }
        }

        val svc = client.goatBotFull("goat", "env-hub")
        svc.loadSnapshot()
        svc.selectModel(ComposerSelection(modelId = "gemini-4-neon", effort = "High", providerInstanceId = "antigravity"))

        // 0. P1-#1 regression: refreshFromLocalState() BEFORE async bot_changed arrives MUST keep
        //    the optimistic pick (baselineProfileJson is pre-RPC, so zero premature snap-back!).
        val beforeBotChanged = (svc.refreshFromLocalState() as M4CResult.Success).value
        assertEquals(
            "Pre-bot_changed refresh must retain optimistic selection without snapping back",
            "gemini-4-neon",
            beforeBotChanged.selectedModel?.modelId,
        )

        // 1. Authoritative bot_changed from another device clears pending override immediately.
        bridge.emitInboundFrame(
            "env-hub",
            "pen-env-hub-1",
            botChangedJson(instanceId = "antigravity", model = "gemini-fast-plain"),
        )
        runCurrent()

        val refreshed = (svc.refreshFromLocalState() as M4CResult.Success).value
        assertEquals(
            "Authoritative server bot_changed must clear localModelOverride and never stay locked forever",
            "gemini-fast-plain",
            refreshed.selectedModel?.modelId,
        )

        // 2. TTL expiry prevents override from ever locking forever even if bot_changed is missed.
        svc.selectModel(ComposerSelection(modelId = "gemini-4-neon", effort = "High", providerInstanceId = "antigravity"))
        nowMs += 20_000L
        val afterTtl = (svc.refreshFromLocalState() as M4CResult.Success).value
        assertEquals("Expired override must fall back to authoritative profile", "gemini-fast-plain", afterTtl.selectedModel?.modelId)

        // 3. ViewModel generation fence discards stale selectModel response if superseded.
        val firstGate = CompletableDeferred<M4CResult<GoatBotFullSnapshot>>()
        val baseSnap = GoatBotFullSnapshot(
            botName = "GOAT Bot",
            machineName = "Mac Studio",
            isOnline = true,
            entries = emptyList(),
            routines = emptyList(),
            selectedModel = ComposerSelection(modelId = "gpt-5.4", providerInstanceId = "codex"),
        )
        var calls = 0
        val racingSvc = object : PreviewGoatBotFullService(baseSnap) {
            override suspend fun selectModel(selection: ComposerSelection): M4CResult<GoatBotFullSnapshot> {
                calls += 1
                return if (calls == 1) {
                    firstGate.await()
                } else {
                    M4CResult.Success(baseSnap.copy(selectedModel = selection))
                }
            }
        }
        val vm = GoatBotFullViewModel(service = racingSvc)
        vm.load()
        runCurrent()
        vm.selectModel(ComposerSelection(modelId = "stale-model", providerInstanceId = "codex"))
        vm.selectModel(ComposerSelection(modelId = "fresh-model", providerInstanceId = "antigravity"))
        firstGate.complete(M4CResult.Success(baseSnap.copy(selectedModel = ComposerSelection(modelId = "stale-model"))))
        runCurrent()
        assertEquals("fresh-model", vm.uiState.value.snapshot?.selectedModel?.modelId)
    }

    @Test
    fun s1p014_midRunCrossProviderSwitchDoesNotMutateThreadModelsAndRendersDeferredSwitchEnKo() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedHosts(store, Triple("env-hub", "Mac Studio", emptyList()))
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        runCurrent()

        connectHost(bridge, "env-hub", "pen-env-hub-1", helloNodeId = "env-hub", label = "Mac Studio")
        bridge.emitInboundFrame("env-hub", "pen-env-hub-1", providersFrameJson())
        bridge.emitInboundFrame("env-hub", "pen-env-hub-1", botChangedJson(instanceId = "codex", model = "gpt-5.4"))
        bridge.emitInboundFrame(
            "env-hub",
            "pen-env-hub-1",
            JSONObject().put("type", "cards_caught_up").put("subId", "sub-ws:cards").toString(),
        )
        runCurrent()

        val scopedKey = HostScopedThreadId.format("env-hub", "thr-bot-1")
        client.runtime.frames.threadModels.apply(
            scopedKey,
            JSONObject().put("modelSelection", JSONObject().put("instanceId", "codex").put("model", "gpt-5.4")),
        )
        client.runtime.threadFlows.getOrPut(scopedKey) {
            kotlinx.coroutines.flow.MutableStateFlow(client.runtime.defaultThreadSnapshot(scopedKey))
        }.value = client.runtime.defaultThreadSnapshot(scopedKey).copy(isStreaming = true)

        bridge.rpcResponder = { req ->
            when (req.method) {
                "update_bot" -> true to JSONObject().put(
                    "bot",
                    JSONObject()
                        .put("botId", "goat")
                        .put("role", "main")
                        .put("name", "GOAT Bot")
                        .put("sessionThreadId", "thr-bot-1")
                        .put(
                            "defaultModelSelection",
                            JSONObject().put("instanceId", "antigravity").put("model", "gemini-4-neon"),
                        ),
                ).toString()
                else -> true to "{}"
            }
        }

        val svc = client.goatBotFull("goat", "env-hub")
        val switched = (svc.selectModel(
            ComposerSelection(modelId = "gemini-4-neon", effort = "High", providerInstanceId = "antigravity"),
        ) as M4CResult.Success).value

        // Active running turn's threadModels MUST remain on codex/gpt-5.4 (NOT mutated mid-run).
        val activeThreadModel = client.runtime.frames.threadModels.current(scopedKey)
        assertEquals("Mid-run switch must NOT mutate active thread's provider", "codex", activeThreadModel.providerInstanceId)
        assertEquals("Mid-run switch must NOT mutate active thread's model", "gpt-5.4", activeThreadModel.modelId)

        // Snapshot exposes deferredModelSwitch while active run continues.
        assertNotNull("Deferred switch UX state must populate mid-run", switched.deferredModelSwitch)
        assertEquals("gemini-4-neon", switched.deferredModelSwitch!!.targetModelId)
        assertEquals("Gemini 4 Neon", switched.deferredModelSwitch!!.targetModelLabel)

        // EN/KO copy checks.
        assertEquals("Gemini 4 Neon · Applies next turn", GoatBotDeferredSwitchCopy.notice("Gemini 4 Neon", Locale.US))
        assertEquals("Switch now", GoatBotDeferredSwitchCopy.switchNowLabel(Locale.US))
        assertEquals("Gemini 4 Neon · 다음 턴에 적용", GoatBotDeferredSwitchCopy.notice("Gemini 4 Neon", Locale.KOREA))
        assertEquals("지금 전환", GoatBotDeferredSwitchCopy.switchNowLabel(Locale.KOREA))

        // Compose render of deferred switch banner + shared stop guard on Switch now.
        val stopCalls = AtomicInteger(0)
        val stopGate = CompletableDeferred<Unit>()
        val uiSvc = object : PreviewGoatBotFullService(
            switched.copy(
                entries = listOf(GoatBotEntry.Bot("b1", "Working on it…", 1_000L)),
            ),
        ) {
            override suspend fun stopActiveRun(): M4CResult<GoatBotFullSnapshot> {
                stopCalls.incrementAndGet()
                stopGate.await()
                return M4CResult.Success(switched.copy(activeRunId = null, deferredModelSwitch = null))
            }
        }
        val vm = GoatBotFullViewModel(service = uiSvc)
        vm.load()
        runCurrent()

        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme {
                    GoatBotChatScreen(viewModel = vm, onBack = {}, onOpenArtifact = null)
                }
            }
            idleFrames()

            val nodes = collectAllSemanticsNodes(activity)
            val tags = extractTestTags(nodes)
            val texts = extractTexts(nodes)
            assertTrue("Expected deferred switch banner rendered", "goat-bot-deferred-switch" in tags)
            assertTrue("Expected Applies next turn copy", texts.any { it.contains("Applies next turn") })
            assertTrue("Expected Switch now button", texts.any { it == "Switch now" })

            // Tapping Switch now AND stopActiveRun concurrently only dispatches ONE interrupt (shared guard).
            val switchNowNode = nodes.first { it.config.getOrNull(SemanticsProperties.TestTag) == "goat-bot-deferred-switch-now" }
            switchNowNode.config[SemanticsActions.OnClick].action?.invoke()
            vm.stopActiveRun()
            runCurrent()
            assertEquals("Shared stop guard must dispatch at most one stopActiveRun", 1, stopCalls.get())
            stopGate.complete(Unit)
            runCurrent()
            assertNull("Deferred switch must clear once turn ends", vm.uiState.value.snapshot?.deferredModelSwitch)
        } finally {
            controller.pause().stop().destroy()
        }

        // When active run ends on host, LiveGoatBotFullService clears deferredModelSwitch automatically.
        client.runtime.threadFlows[scopedKey]!!.value = client.runtime.defaultThreadSnapshot(scopedKey).copy(isStreaming = false)
        val afterFinish = (svc.refreshFromLocalState() as M4CResult.Success).value
        assertNull("Deferred switch clears automatically when run ends", afterFinish.deferredModelSwitch)

        // P1-#2 regression: secondary chat tab does NOT inherit primary deferredModelSwitch and
        // routes selectModel via `change_thread` instead of mutating primary `update_bot`.
        val tab2ScopedKey = HostScopedThreadId.format("env-hub", "thr-tab-2")
        client.runtime.frames.threadModels.apply(
            tab2ScopedKey,
            JSONObject().put("modelSelection", JSONObject().put("instanceId", "codex").put("model", "gpt-5.4")),
        )
        client.runtime.threadFlows.getOrPut(tab2ScopedKey) {
            kotlinx.coroutines.flow.MutableStateFlow(client.runtime.defaultThreadSnapshot(tab2ScopedKey))
        }.value = client.runtime.defaultThreadSnapshot(tab2ScopedKey).copy(isStreaming = true)
        val tab2Loaded = (svc.selectChatTab("tab-2", "thr-tab-2") as M4CResult.Success).value
        assertNull("Secondary chat tab must NOT show primary bot's deferred switch banner", tab2Loaded.deferredModelSwitch)

        val updateBotCountBeforeTab2 = bridge.sentRpcs.count { it.method == "update_bot" }
        assertTrue(
            svc.selectModel(ComposerSelection(modelId = "gemini-4-neon", effort = "High", providerInstanceId = "antigravity"))
                is M4CResult.Success,
        )
        assertEquals("Secondary tab selectModel must NOT call update_bot", updateBotCountBeforeTab2, bridge.sentRpcs.count { it.method == "update_bot" })
        val changeThreadRpc = bridge.sentRpcs.last { it.method == "change_thread" }
        val changeParams = JSONObject(changeThreadRpc.paramsJson)
        assertEquals("thr-tab-2", changeParams.getString("threadId"))
        assertEquals("thought_level", changeParams.getJSONObject("modelSelection").getJSONArray("options").getJSONObject(0).getString("id"))
    }

    // ---- S1-P1-17: Remote Hub bot routines never hit local secondary & resolveProposal routes direct Hub ----

    @Test
    fun s1p117_remoteHubBotRoutinesNeverHitLocalSecondaryAndDirectHubRoutesProposalsAndRoutines() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedHosts(store, Triple("env-sec", "MacBook Air", emptyList()))
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        runCurrent()

        connectHost(bridge, "env-sec", "pen-env-sec-1", helloNodeId = "node-sec", label = "MacBook Air")
        bridge.emitInboundFrame(
            "env-sec",
            "pen-env-sec-1",
            JSONObject()
                .put("type", "host_status")
                .put("contractsVersion", 2)
                .put(
                    "poolOwner",
                    JSONObject()
                        .put("clusterId", "cls-1")
                        .put("generation", "2")
                        .put("rosterRevision", "4")
                        .put("nodeId", "hub-remote")
                        .put("phase", "ready"),
                )
                .toString(),
        )
        runCurrent()

        bridge.rpcResponder = { true to "{}" }
        val remoteOnlySvc = client.goatBotFull("goat", "hub-remote")

        // Case A: Remote-only Hub (Hub not directly paired) fails closed & NEVER sends 1-hop frames to env-sec.
        assertTrue(remoteOnlySvc.setRoutineEnabled("routine-1", false) is M4CResult.Failure)
        assertTrue(remoteOnlySvc.runRoutineNow("routine-1") is M4CResult.Failure)
        assertTrue(remoteOnlySvc.resolveProposal("prop-1", true) is M4CResult.Failure)
        assertFalse(
            "update_scheduled_task must NEVER hit local secondary env-sec",
            bridge.sentRpcs.any { it.method == "update_scheduled_task" && it.environmentId == "env-sec" },
        )
        assertFalse(
            "run_scheduled_task must NEVER hit local secondary env-sec",
            bridge.sentRpcs.any { it.method == "run_scheduled_task" && it.environmentId == "env-sec" },
        )
        assertFalse(
            "resolve_bot_proposal must NEVER hit local secondary env-sec",
            bridge.sentRpcs.any { it.method == "resolve_bot_proposal" && it.environmentId == "env-sec" },
        )

        // Case B: When the Hub IS directly connected on another pairing (even if generation differs so
        // resolveRoute keeps isRemoteHub = true), routines & proposals MUST route directly to env-hub-direct!
        val bridge2 = FakeNativeClientBridge()
        val store2 = InMemorySecretStore()
        seedHosts(
            store2,
            Triple("env-sec", "MacBook Air", emptyList()),
            Triple("env-hub-direct", "Mac Studio", emptyList()),
        )
        val client2 = LiveGoatCoreClient(PenChannel.DEV, bridge2, store2, dispatcher)
        runCurrent()
        val secSock = bridge2.openedManagedSockets.first { it.first == "env-sec" }.second.socketId
        val hubSock = bridge2.openedManagedSockets.first { it.first == "env-hub-direct" }.second.socketId
        connectHost(bridge2, "env-sec", secSock, helloNodeId = "node-sec", label = "MacBook Air")
        connectHost(bridge2, "env-hub-direct", hubSock, helloNodeId = "hub-remote", label = "Mac Studio")
        bridge2.emitInboundFrame(
            "env-sec",
            secSock,
            JSONObject()
                .put("type", "host_status")
                .put("contractsVersion", 2)
                .put(
                    "poolOwner",
                    JSONObject()
                        .put("clusterId", "cls-1")
                        .put("generation", "2")
                        .put("rosterRevision", "5")
                        .put("nodeId", "hub-remote")
                        .put("phase", "ready"),
                )
                .toString(),
        )
        // Hub has slightly different rosterRevision so resolveRoute stays isRemoteHub = true.
        bridge2.emitInboundFrame(
            "env-hub-direct",
            hubSock,
            JSONObject()
                .put("type", "host_status")
                .put("contractsVersion", 2)
                .put(
                    "poolOwner",
                    JSONObject()
                        .put("clusterId", "cls-1")
                        .put("generation", "2")
                        .put("rosterRevision", "4")
                        .put("nodeId", "hub-remote")
                        .put("phase", "ready"),
                )
                .toString(),
        )
        runCurrent()
        bridge2.rpcResponder = { true to "{}" }

        val dualSvc = client2.goatBotFull("goat", "env-sec")
        assertTrue("Direct Hub setRoutineEnabled must succeed", dualSvc.setRoutineEnabled("r1", false) is M4CResult.Success)
        assertTrue("Direct Hub runRoutineNow must succeed", dualSvc.runRoutineNow("r1") is M4CResult.Success)
        assertTrue("Direct Hub resolveProposal must succeed (not blocked)", dualSvc.resolveProposal("prop-1", true) is M4CResult.Success)

        assertTrue(bridge2.sentRpcs.any { it.method == "update_scheduled_task" && it.environmentId == "env-hub-direct" })
        assertTrue(bridge2.sentRpcs.any { it.method == "run_scheduled_task" && it.environmentId == "env-hub-direct" })
        assertTrue(bridge2.sentRpcs.any { it.method == "resolve_bot_proposal" && it.environmentId == "env-hub-direct" })
        assertFalse(bridge2.sentRpcs.any { it.method == "update_scheduled_task" && it.environmentId == "env-sec" })
        assertFalse(bridge2.sentRpcs.any { it.method == "run_scheduled_task" && it.environmentId == "env-sec" })
        assertFalse(bridge2.sentRpcs.any { it.method == "resolve_bot_proposal" && it.environmentId == "env-sec" })

        // R2 P1 regression: uploadAttachments fails closed on remote-only Hub and never uploads 1-hop to secondary.
        val draftAtt = listOf(
            si.goat.mobile.features.bots.chat.GoatBotDraftAttachment(
                id = "att-1",
                name = "note.txt",
                mimeType = "text/plain",
                sizeBytes = 12L,
            ),
        )
        assertTrue(
            "Remote-only Hub uploadAttachments must fail closed instead of uploading to local secondary",
            remoteOnlySvc.uploadAttachments(draftAtt) is M4CResult.Failure,
        )
    }

    // ---- S2-P1-8: Real Bot Files (list_bot_artifacts / read_bot_artifact + artifact fallback + UI) ----

    @Test
    fun s2p18_realBotFilesDirectRpcArtifactFallbackHydrationPathGuardAndHomeUi() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedHosts(store, Triple("env-hub", "Mac Studio", emptyList()))
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        runCurrent()

        connectHost(bridge, "env-hub", "pen-env-hub-1", helloNodeId = "env-hub", label = "Mac Studio")
        bridge.emitInboundFrame("env-hub", "pen-env-hub-1", botChangedJson())
        bridge.emitInboundFrame(
            "env-hub",
            "pen-env-hub-1",
            JSONObject().put("type", "cards_caught_up").put("subId", "sub-ws:cards").toString(),
        )
        runCurrent()

        // Case A: Host directly serves list_bot_artifacts + read_bot_artifact (text & base64 image).
        val pngBytes = byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47)
        bridge.rpcResponder = { req ->
            when (req.method) {
                "list_bot_artifacts" -> true to JSONObject()
                    .put(
                        "artifacts",
                        JSONArray()
                            .put(
                                JSONObject()
                                    .put("relativePath", "reports/daily.md")
                                    .put("size", 2048L)
                                    .put("modifiedAt", "2026-12-21T10:00:00Z"),
                            )
                            .put(
                                JSONObject()
                                    .put("relativePath", "charts/plot.png")
                                    .put("size", 5120L)
                                    .put("mimeType", "image/png")
                                    .put("modifiedAt", "2026-12-10T10:00:00Z"),
                            ),
                    )
                    .toString()
                "read_bot_artifact" -> {
                    val path = JSONObject(req.paramsJson).getString("relativePath")
                    if (path.endsWith(".png")) {
                        true to JSONObject()
                            .put("status", "chunk")
                            .put("eof", true)
                            .put("mimeType", "image/png")
                            .put("dataBase64", Base64.encodeToString(pngBytes, Base64.NO_WRAP))
                            .toString()
                    } else {
                        true to JSONObject()
                            .put("status", "chunk")
                            .put("eof", true)
                            .put("text", "# Daily Summary\nAll green.")
                            .toString()
                    }
                }
                else -> true to "{}"
            }
        }

        val svc = client.goatBotFull("goat", "env-hub")
        val loaded = svc.loadSnapshot() as M4CResult.Success
        assertEquals(2, loaded.value.libraryFiles.size)
        assertEquals("reports/daily.md", loaded.value.libraryFiles[0].relativePath)
        assertEquals(2048L, loaded.value.libraryFiles[0].sizeBytes)
        assertEquals("2 KB", loaded.value.libraryFiles[0].sizeLabel)

        val textPreview = svc.readBotFilePreview(loaded.value.libraryFiles[0]) as M4CResult.Success
        assertEquals(GoatBotFilePreview.Text("# Daily Summary\nAll green.", truncated = false), textPreview.value)

        val imgPreview = svc.readBotFilePreview(loaded.value.libraryFiles[1]) as M4CResult.Success
        assertTrue(imgPreview.value is GoatBotFilePreview.Image)
        assertTrue(pngBytes.contentEquals((imgPreview.value as GoatBotFilePreview.Image).bytes))

        // Path traversal guard rejects bad paths client-side BEFORE issuing read_bot_artifact.
        val rpcsBeforeTraversal = bridge.sentRpcs.size
        assertFalse(GoatBotFilesFormatting.isSafeBotArtifactRelativePath("../etc/passwd"))
        assertFalse(GoatBotFilesFormatting.isSafeBotArtifactRelativePath("/abs/path.txt"))
        assertFalse(GoatBotFilesFormatting.isSafeBotArtifactRelativePath("a\\b.txt"))
        assertTrue(
            svc.readBotFilePreview(GoatBotLibraryFile("../etc/passwd", 10L, 0L)) is M4CResult.Failure,
        )
        assertEquals("Path traversal must not issue any RPC", rpcsBeforeTraversal, bridge.sentRpcs.size)

        // Case B: GOAT 2 Rust host rejects list_bot_artifacts (errorCode="bad_frame", message="not a valid list_bot_artifacts frame") ->
        // falls back to artifact_list + bounded artifact_get real rawBytes hydration + artifact_read_text!
        val fallbackBridgeBase = FakeNativeClientBridge()
        val fallbackReqSeq = AtomicInteger(100)
        val fallbackBridge = object : NativeClientBridge by fallbackBridgeBase {
            override fun sendRpcRequest(
                environmentId: String,
                method: String,
                paramsJson: String,
                socketId: String,
                attachmentEpoch: Long,
                clientRequestId: String?,
                timeoutMs: Long?,
                sendViaPen: Boolean,
                nowMs: Long,
            ): NativeRpcOutboundFrame {
                if (method == "list_bot_artifacts") {
                    val reqId = "req-bf-${fallbackReqSeq.getAndIncrement()}"
                    fallbackBridgeBase.sentRpcs.add(
                        FakeNativeClientBridge.SentRpc(environmentId, method, paramsJson, clientRequestId, reqId, timeoutMs),
                    )
                    fallbackBridgeBase.emitChange(
                        NativeClientChange(
                            kind = NativeChangeKind.RPC_RESPONSE_RECEIVED,
                            environmentId = environmentId,
                            requestId = reqId,
                            method = method,
                            ok = false,
                            errorCodeText = "bad_frame",
                            errorMessage = "not a valid list_bot_artifacts frame",
                            revision = fallbackReqSeq.get().toLong(),
                        ),
                    )
                    return NativeRpcOutboundFrame(environmentId, socketId, attachmentEpoch, reqId, clientRequestId, null, paramsJson)
                }
                return fallbackBridgeBase.sendRpcRequest(
                    environmentId, method, paramsJson, socketId, attachmentEpoch, clientRequestId, timeoutMs, sendViaPen, nowMs,
                )
            }
        }
        val fallbackStore = InMemorySecretStore()
        seedHosts(fallbackStore, Triple("env-hub", "Mac Studio", emptyList()))
        val fallbackClient = LiveGoatCoreClient(PenChannel.DEV, fallbackBridge, fallbackStore, dispatcher)
        runCurrent()
        val fbSock = fallbackBridgeBase.openedManagedSockets.first { it.first == "env-hub" }.second.socketId
        connectHost(fallbackBridgeBase, "env-hub", fbSock, helloNodeId = "env-hub", label = "Mac Studio")
        fallbackBridgeBase.emitInboundFrame("env-hub", fbSock, botChangedJson())
        fallbackBridgeBase.emitInboundFrame(
            "env-hub",
            fbSock,
            JSONObject().put("type", "cards_caught_up").put("subId", "sub-ws:cards").toString(),
        )
        runCurrent()
        fallbackBridgeBase.rpcResponder = { req ->
            when (req.method) {
                "artifact_list" -> true to JSONObject()
                    .put(
                        "artifactList",
                        JSONObject().put(
                            "artifacts",
                            JSONArray().put(
                                JSONObject()
                                    .put("artifactId", "art-1")
                                    .put("kind", "markdown")
                                    .put("title", "Q4/Release Notes")
                                    .put("latestVersion", 2)
                                    .put("updatedAtMs", 1_700_000_000_000L),
                            ),
                        ),
                    )
                    .toString()
                "artifact_get" -> true to JSONObject()
                    .put(
                        "artifactDetail",
                        JSONObject().put(
                            "versions",
                            JSONArray().put(JSONObject().put("version", 2).put("rawBytes", 3456L)),
                        ),
                    )
                    .toString()
                "artifact_read_text" -> true to JSONObject()
                    .put("artifactText", JSONObject().put("text", "Hydrated artifact body"))
                    .toString()
                else -> true to "{}"
            }
        }
        val fallbackSvc = fallbackClient.goatBotFull("goat", "env-hub")
        val fallbackListing = (fallbackSvc.loadBotFiles() as M4CResult.Success).value
        assertTrue(fallbackListing.supported)
        assertEquals(1, fallbackListing.files.size)
        val artFile = fallbackListing.files.single()
        assertEquals("markdown/Q4-Release Notes.md", artFile.relativePath)
        assertEquals(3456L, artFile.sizeBytes)
        assertTrue(artFile.sizeKnown)
        assertEquals("art-1", artFile.artifactId)
        val artPreview = (fallbackSvc.readBotFilePreview(artFile) as M4CResult.Success).value
        assertEquals(GoatBotFilePreview.Text("Hydrated artifact body", truncated = false), artPreview)

        // Pure formatting: filter + period grouping + pagination.
        val nowMs = 1_766_311_200_000L // 2025-12-21T10:00:00Z
        val todayFile = GoatBotLibraryFile("reports/today.md", 1024L, nowMs - 1_000L)
        val weekFile = GoatBotLibraryFile("media/shot.png", 4096L, nowMs - 3L * 86_400_000L)
        val olderFile = GoatBotLibraryFile("archive/old.txt", 512L, nowMs - 20L * 86_400_000L)
        val allFiles = listOf(todayFile, weekFile, olderFile)
        assertEquals(listOf(weekFile), GoatBotFilesFormatting.filter(allFiles, GoatBotFilesFilter.MEDIA, ""))
        assertEquals(listOf(todayFile, olderFile), GoatBotFilesFormatting.filter(allFiles, GoatBotFilesFilter.FILES, ""))
        assertEquals(listOf(todayFile), GoatBotFilesFormatting.filter(allFiles, GoatBotFilesFilter.ALL, "TODAY"))
        val grouped = GoatBotFilesFormatting.groupByPeriod(allFiles, nowMs, limit = 2, zone = ZoneOffset.UTC)
        assertEquals(listOf(GoatBotFilesPeriod.TODAY, GoatBotFilesPeriod.WEEK), grouped.groups.map { it.period })
        assertEquals(1, grouped.hiddenCount)

        // P2-#6 regression: binary base64 payloads return Unavailable (never garbled U+FFFD text)
        // and SVG returns Text instead of raster Image.
        val binaryBytes = byteArrayOf(0xFF.toByte(), 0xFE.toByte(), 0x00, 0x01, 0x80.toByte())
        val binaryPreview = si.goat.mobile.features.bots.LiveGoatBotFilesClient.parseBotArtifactReadPreview(
            JSONObject()
                .put("status", "chunk")
                .put("eof", true)
                .put("mimeType", "application/octet-stream")
                .put("dataBase64", Base64.encodeToString(binaryBytes, Base64.NO_WRAP)),
            GoatBotLibraryFile("bin/archive.bin", 5L, 0L),
        )
        assertTrue("Binary payload must return Unavailable, not garbled UTF-8 text", binaryPreview is GoatBotFilePreview.Unavailable)

        val svgBytes = "<svg xmlns=\"http://www.w3.org/2000/svg\"/>".toByteArray(Charsets.UTF_8)
        val svgPreview = si.goat.mobile.features.bots.LiveGoatBotFilesClient.parseBotArtifactReadPreview(
            JSONObject()
                .put("status", "chunk")
                .put("eof", true)
                .put("mimeType", "image/svg+xml")
                .put("dataBase64", Base64.encodeToString(svgBytes, Base64.NO_WRAP)),
            GoatBotLibraryFile("icons/logo.svg", svgBytes.size.toLong(), 0L, mimeType = "image/svg+xml"),
        )
        assertEquals(
            "SVG must decode as Text rather than failing raster BitmapFactory decode",
            GoatBotFilePreview.Text("<svg xmlns=\"http://www.w3.org/2000/svg\"/>", truncated = false),
            svgPreview,
        )

        // ViewModel Home -> Library tab auto-loads files, reconciles pullRefresh(), clears sticky offline failure, and opens preview.
        val newFile = GoatBotLibraryFile("reports/new-after-ptr.md", 2048L, nowMs)
        var currentSnap = GoatBotFullSnapshot(
            botName = "GOAT Bot",
            machineName = "Mac Studio",
            isOnline = true,
            entries = emptyList(),
            routines = emptyList(),
            libraryFiles = listOf(todayFile, weekFile),
        )
        val dynamicSvc = object : PreviewGoatBotFullService(currentSnap) {
            override suspend fun loadSnapshot(): M4CResult<GoatBotFullSnapshot> = M4CResult.Success(currentSnap)
            override suspend fun refreshSnapshot(): M4CResult<GoatBotFullSnapshot> = M4CResult.Success(currentSnap)
            override suspend fun loadBotFiles(): M4CResult<si.goat.mobile.features.bots.chat.GoatBotFilesListingResult> =
                if (!currentSnap.isOnline) {
                    M4CResult.Failure(M4CServiceError.Offline("Offline"))
                } else {
                    M4CResult.Success(si.goat.mobile.features.bots.chat.GoatBotFilesListingResult(currentSnap.libraryFiles))
                }
        }
        val vm = GoatBotFullViewModel(service = dynamicSvc, clock = { nowMs })
        vm.load()
        runCurrent()
        vm.openHomeSheet()
        vm.selectHomeTab(GoatBotHomeTab.LIBRARY)
        runCurrent()
        assertEquals(GoatBotFilesLoadPhase.LOADED, vm.uiState.value.botFilesPhase)
        assertEquals(2, vm.uiState.value.botFiles.size)

        // P1-#3a regression: pullRefresh() surfaces new snapshot.libraryFiles even after botFilesPhase == LOADED.
        currentSnap = currentSnap.copy(libraryFiles = listOf(todayFile, weekFile, newFile))
        vm.pullRefresh()
        runCurrent()
        assertEquals("pullRefresh must reconcile state.botFiles with fresh snapshot.libraryFiles", 3, vm.uiState.value.botFiles.size)

        // P1-#3b regression: offline failure clears when reconnecting with an online empty snapshot.
        currentSnap = currentSnap.copy(isOnline = false, libraryFiles = emptyList())
        vm.loadBotFiles(force = true)
        runCurrent()
        assertEquals(GoatBotFilesLoadPhase.FAILED, vm.uiState.value.botFilesPhase)
        currentSnap = currentSnap.copy(isOnline = true, libraryFiles = emptyList())
        vm.pullRefresh()
        runCurrent()
        assertEquals("Online reconnect must clear sticky offline FAILED phase", GoatBotFilesLoadPhase.LOADED, vm.uiState.value.botFilesPhase)
        assertNull(vm.uiState.value.botFilesError)

        vm.openBotFilePreview(todayFile)
        runCurrent()
        assertNotNull(vm.uiState.value.presentedFilePreview)
        assertFalse(vm.uiState.value.presentedFilePreview!!.isLoading)
        assertTrue(vm.uiState.value.presentedFilePreview!!.preview is GoatBotFilePreview.Text)
    }

    // ---- S2-P1-11: Bot Chat Find multi-match/entry, excerpt, auto-focus & Load earlier ----

    @Test
    fun s2p111_botChatFindMultiMatchExcerptAutoFocusAndLoadEarlier() = runTest {
        val entries = listOf(
            GoatBotEntry.Bot("b1", "Alpha beta **alpha** gamma ALPHA", 1_000L),
            GoatBotEntry.User("u1", "Another alpha line", 2_000L, GoatBotDelivery.SENT),
        )
        val matches = GoatBotFindMatches.findMatches(entries, "alpha")
        assertEquals(
            "Find must return every occurrence within an entry (3 in b1 + 1 in u1 = 4), not cap at 1/entry",
            listOf("b1", "b1", "b1", "u1"),
            matches.map { it.entryId },
        )
        assertEquals(listOf(0, 1, 2, 0), matches.map { it.occurrence })
        val excerpt = findExcerpt(matches[1])
        assertEquals("alpha", excerpt.match.lowercase(Locale.ROOT))
        assertTrue("Markdown bold markers must be stripped in excerpt", !excerpt.before.contains("**"))

        // Compose render of GoatBotChatScreen with Find open shows ConversationFindBar excerpt + Load earlier!
        val loadOlderCalls = AtomicInteger(0)
        val snap = GoatBotFullSnapshot(
            botName = "GOAT Bot",
            machineName = "Mac Studio",
            isOnline = true,
            entries = entries,
            routines = emptyList(),
            hasMoreHistory = true,
            canFindInChat = true,
        )
        val svc = object : PreviewGoatBotFullService(snap) {
            override suspend fun loadOlderHistory(): M4CResult<GoatBotFullSnapshot> {
                loadOlderCalls.incrementAndGet()
                return M4CResult.Success(snap)
            }
        }
        val vm = GoatBotFullViewModel(service = svc)
        vm.load()
        runCurrent()
        vm.openFind()
        vm.updateFindQuery("alpha")
        runCurrent()
        assertEquals(4, vm.uiState.value.findMatches.size)
        assertEquals(1, vm.uiState.value.findOpenId)

        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme {
                    GoatBotChatScreen(viewModel = vm, onBack = {}, onOpenArtifact = null)
                }
            }
            idleFrames(8)

            val nodes = collectAllSemanticsNodes(activity)
            val texts = extractTexts(nodes)
            assertTrue("Expected multi-match counter 4/4 in ConversationFindBar: $texts", texts.any { it == "4/4" })
            val loadOlderNode = nodes.firstOrNull { node ->
                val txt = node.config.getOrNull(SemanticsProperties.Text)?.joinToString("") { it.text }.orEmpty()
                txt.contains("Load older", ignoreCase = true) || txt.contains("Load earlier", ignoreCase = true)
            }
            assertNotNull("Expected Load earlier/older action in Bot Chat Find bar when hasMoreHistory=true: $texts", loadOlderNode)
            val clickableNode = generateSequence(loadOlderNode) { it.parent }
                .firstOrNull { it.config.getOrNull(SemanticsActions.OnClick) != null }
            assertNotNull("Expected clickable Load older ancestor", clickableNode)
            val callsBeforeClick = loadOlderCalls.get()
            clickableNode!!.config[SemanticsActions.OnClick].action?.invoke()
            runCurrent()
            assertTrue("Clicking Load earlier in Find bar must invoke loadOlderHistory()", loadOlderCalls.get() > callsBeforeClick)
        } finally {
            controller.pause().stop().destroy()
        }

        // Verify GoatBotChatChrome delegates to ConversationFindBar (FocusRequester auto-focus + excerpt).
        val chromeSrc = readMainSource("features/bots/chat/GoatBotChatChrome.kt")
        assertTrue("GoatBotChatChrome must use ConversationFindBar", chromeSrc.contains("ConversationFindBar("))

        // P1-#4 regression: opening Home sheet closes Find AND clears focusedFindMatch so auto-scroll is never stuck.
        assertNotNull(vm.uiState.value.focusedFindMatch)
        vm.openHomeSheet()
        runCurrent()
        assertFalse(vm.uiState.value.findOpen)
        assertEquals("", vm.uiState.value.findQuery)
        assertTrue(vm.uiState.value.findMatches.isEmpty())
        assertNull("openHomeSheet must clear focusedFindMatch", vm.uiState.value.focusedFindMatch)
    }

    // ---- S2-P1-13: BotChat Pull-to-Refresh ----

    @Test
    fun s2p113_botChatTranscriptSupportsPullToRefreshAndForcesReadPage() = runTest {
        val transcriptSrc = readMainSource("features/bots/chat/GoatBotChatTranscript.kt")
        assertTrue(
            "GoatBotChatTranscript.kt must wire Material 3 PullToRefreshBox",
            transcriptSrc.contains("PullToRefreshBox"),
        )

        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedHosts(store, Triple("env-hub", "Mac Studio", emptyList()))
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        runCurrent()

        connectHost(bridge, "env-hub", "pen-env-hub-1", helloNodeId = "env-hub", label = "Mac Studio")
        bridge.emitInboundFrame("env-hub", "pen-env-hub-1", botChangedJson())
        bridge.emitInboundFrame(
            "env-hub",
            "pen-env-hub-1",
            JSONObject().put("type", "cards_caught_up").put("subId", "sub-ws:cards").toString(),
        )
        runCurrent()

        bridge.rpcResponder = { req ->
            when (req.method) {
                "read_page" -> true to JSONObject()
                    .put("hasMore", false)
                    .put("lines", JSONArray())
                    .toString()
                else -> true to "{}"
            }
        }

        val svc = client.goatBotFull("goat", "env-hub")
        val vm = GoatBotFullViewModel(service = svc)
        vm.load()
        runCurrent()
        val readPagesAfterLoad = bridge.sentRpcs.count { it.method == "read_page" }
        assertTrue("Initial load must call read_page", readPagesAfterLoad >= 1)

        // pullRefresh MUST force a fresh read_page even on an already-loaded socket and clear isRefreshing.
        vm.pullRefresh()
        runCurrent()
        assertFalse("isRefreshing must clear after pullRefresh completes", vm.uiState.value.isRefreshing)
        assertEquals(
            "pullRefresh must force a fresh read_page RPC",
            readPagesAfterLoad + 1,
            bridge.sentRpcs.count { it.method == "read_page" },
        )

        // Compose render exposes the PTR wrapper tag.
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme {
                    GoatBotChatScreen(viewModel = vm, onBack = {}, onOpenArtifact = null)
                }
            }
            idleFrames()
            val tags = extractTestTags(collectAllSemanticsNodes(activity))
            assertTrue("Expected goat-bot-chat-ptr PullToRefreshBox tag", "goat-bot-chat-ptr" in tags)
        } finally {
            controller.pause().stop().destroy()
        }
    }

    // ---- Board seq 920 P2 Addendum: Bot list preview strips markdown table separators (EN & KO) ----

    @Test
    fun seq920_botPlainLineAndStatusStripMarkdownTableSeparatorsAndPipesEnKo() {
        val koTable = """
            | 항목 | 상태 |
            | --- | :---: |
            | 빌드 | 완료 |
        """.trimIndent()
        assertEquals("항목 상태 빌드 완료", si.goat.mobile.features.bots.botPlainLine(koTable))

        val enTable = """
            | Service | Result |
            | :--- | ---: |
            | Android | Green |
        """.trimIndent()
        assertEquals("Service Result Android Green", si.goat.mobile.features.bots.botPlainLine(enTable))

        // Already-flattened separator fragments from card latestAnswerExcerpt (observed on bot "아이린").
        assertEquals(
            "항목 상태 빌드 완료",
            si.goat.mobile.features.bots.botPlainLine("항목 상태 --- --- 빌드 완료"),
        )
        assertEquals(
            "Service Result Android Green",
            si.goat.mobile.features.bots.botPlainLine("Service Result :--- ---: Android Green"),
        )
        assertEquals("", si.goat.mobile.features.bots.botPlainLine("| --- | --- |"))
        assertEquals("", si.goat.mobile.features.bots.botPlainLine("--- ---"))
        assertEquals("", si.goat.mobile.features.bots.botPlainLine("___"))

        // When a bot's latestAnswer is only a table separator, botStatusLine falls back to purpose/role instead of "--- ---".
        val irene = si.goat.mobile.features.bots.BotRosterEntry(
            id = "bot-irene",
            name = "아이린",
            isMain = false,
            purpose = "일정 요약 도우미",
            latestAnswer = "| --- | --- |",
        )
        assertEquals(
            "일정 요약 도우미",
            si.goat.mobile.features.bots.botStatusLine(irene, "Mac Studio", 0L).subtitle,
        )
    }
}
