package si.goat.mobile.features.settings

import android.content.Context
import android.os.Build
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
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
import si.goat.mobile.features.settings.notifications.SettingsAgentAlertScope
import si.goat.mobile.features.settings.notifications.SettingsPreviewSuppression
import si.goat.mobile.features.settings.pages.SettingsControl
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.pages.SettingsPageUi
import si.goat.mobile.features.settings.pages.SettingsPages
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.detail.ModelPickerFavoritesStore
import si.goat.mobile.features.threads.detail.ModelPickerState
import si.goat.mobile.preview.SettingsSuiteFixtures
import java.util.concurrent.ConcurrentHashMap

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [Build.VERSION_CODES.TIRAMISU])
class Beta17SettingsPreviewsFavoritesTest {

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

    private lateinit var appContext: Context
    private val mainDispatcher = StandardTestDispatcher()

    @Before
    fun setUp() {
        Dispatchers.setMain(mainDispatcher)
        appContext = RuntimeEnvironment.getApplication()
        ModelPickerFavoritesStore.resetForTesting(appContext)
        SettingsPreviewSuppression.resetForTesting()
        LiveSettingsBeta17Registry.resetForTesting()
        LiveSettingsSuiteRuntimeBindings.updateScope(SettingsScope())
        LiveSettingsSuiteRuntimeBindings.attach(appContext, null)
    }

    @After
    fun tearDown() {
        ModelPickerFavoritesStore.resetForTesting(appContext)
        SettingsPreviewSuppression.resetForTesting()
        LiveSettingsBeta17Registry.resetForTesting()
        LiveSettingsSuiteRuntimeBindings.updateScope(SettingsScope())
        Dispatchers.resetMain()
    }

    private fun TestScope.attachLiveClient(
        bridge: FakeNativeClientBridge,
        dispatcher: kotlinx.coroutines.CoroutineDispatcher,
        envId: String = "env-b17-host",
        hostName: String = "Mac Studio",
    ): Pair<LiveGoatCoreClient, String> {
        val store = InMemorySecretStore()
        store.putString(
            LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
            JSONArray().put(
                JSONObject()
                    .put("environmentId", envId)
                    .put("label", hostName)
                    .put("nodeId", "pennode26charbase32abcdefg")
                    .put("remoteNoisePubB64", ApprovalCodec.encode(ByteArray(32) { 0x22 }))
                    .put("deviceId", "phone-dev-b17-1")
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
        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject()
                .put("type", "phone_hello")
                .put("environmentId", envId)
                .put("label", hostName)
                .put("phoneId", "phone-local-b17-01")
                .put(
                    "hello",
                    JSONObject()
                        .put("protocolVersion", 2)
                        .put("hostVersion", "2.5.0")
                        .put("capabilities", JSONArray().put("host_memory").put("goat_bot_home").put("model_favorites")),
                )
                .put(
                    "scopes",
                    JSONArray()
                        .put("orchestration:read")
                        .put("orchestration:operate")
                        .put("settings:write"),
                )
                .toString(),
        )
        runCurrent()
        return client to socketId
    }

    // ---- B18-SET-01 (#6886): Host hidePreviews Sync ----

    @Test
    fun b18_set01_notificationsPageShowsHidePreviewsToggleWhenConnectedAndHidesWhenOffline() {
        val base = SettingsSuiteFixtures.snapshot()
        assertFalse("hidePreviews must default to false", base.notifications.hidePreviews)

        val connectedPage = SettingsPages.build(SettingsRoute.NOTIFICATIONS, base, SettingsPageUi())
        val privacySection = connectedPage.sections.firstOrNull { it.title == "Privacy" }
        assertNotNull("Privacy section must appear when host is connected", privacySection)
        val toggle = privacySection!!.controls.single { it.id == SettingsControlIds.NOTIFICATIONS_HIDE_PREVIEWS } as SettingsControl.Toggle
        assertEquals("Hide notification previews", toggle.label)
        assertEquals(
            "Hide message snippets in push and desktop notifications, showing a generic update instead.",
            toggle.subtitle,
        )
        assertFalse(toggle.checked)
        assertTrue(toggle.enabled)

        val readOnlyPage = SettingsPages.build(
            SettingsRoute.NOTIFICATIONS,
            base.copy(notifications = base.notifications.copy(canWriteNotifications = false, hidePreviews = true)),
            SettingsPageUi(),
        )
        val readOnlyToggle = readOnlyPage.sections.flatMap { it.controls }
            .single { it.id == SettingsControlIds.NOTIFICATIONS_HIDE_PREVIEWS } as SettingsControl.Toggle
        assertTrue(readOnlyToggle.checked)
        assertFalse("Toggle must be disabled when canWriteNotifications is false", readOnlyToggle.enabled)

        val disconnectedPage = SettingsPages.build(
            SettingsRoute.NOTIFICATIONS,
            base.copy(environments = base.environments.map { it.copy(connected = false) }),
            SettingsPageUi(),
        )
        assertNull(disconnectedPage.sections.firstOrNull { it.title == "Privacy" })
    }

    @Test
    fun b18_set01_rustWave2AdapterValidatesHidePreviewsStrictlyAndPreservesSiblings() {
        val current = JSONObject()
            .put("turnCompleteMode", "unfocused")
            .put("phoneOnlyWhenAway", true)
            .put("muteExemptNeedsYou", true)
            .put("agentScope", "owned_agents_only")
        val merged = RustWave2SettingsAdapter.previewMergedNotificationsJson(
            current,
            JSONObject().put("hidePreviews", true),
        )
        assertTrue(merged.getBoolean("hidePreviews"))
        assertEquals("owned_agents_only", merged.getString("agentScope"))
        assertEquals("unfocused", merged.getString("turnCompleteMode"))

        var threw = false
        try {
            RustWave2SettingsAdapter.previewMergedNotificationsJson(
                current,
                JSONObject().put("hidePreviews", "true"),
            )
        } catch (_: IllegalArgumentException) {
            threw = true
        }
        assertTrue("Non-boolean hidePreviews must be rejected", threw)
    }

    @Test
    fun b18_set01_liveSubscribeSettingsHydratesHidePreviewsAndResetsWhenOmittedFalse() = runTest(mainDispatcher) {
        val dispatcher = mainDispatcher
        val envId = "env-b17-notif"
        val sentRpcParams = mutableListOf<Pair<String, JSONObject>>()
        val bridge = FakeNativeClientBridge()
        var failNextUpdate = false
        bridge.rpcResponder = { req ->
            val params = runCatching { JSONObject(req.paramsJson) }.getOrElse { JSONObject() }
            sentRpcParams += req.method to params
            when (req.method) {
                "update_settings" -> if (failNextUpdate) {
                    false to "Host refused hidePreviews write."
                } else {
                    true to JSONObject().put("settings", params).toString()
                }
                else -> true to "{}"
            }
        }
        val (client, socketId) = attachLiveClient(bridge, dispatcher, envId = envId)
        val service = client.settingsSuite as LiveSettingsSuiteService

        // 1. Live subscribe_settings frame with hidePreviews=true hydrates snapshot & suppression state.
        bridge.emitInboundFrame(
            environmentId = envId,
            socketId = socketId,
            rawJson = JSONObject()
                .put("type", "settings")
                .put(
                    "settings",
                    JSONObject().put(
                        "notifications",
                        JSONObject()
                            .put("turnCompleteMode", "always")
                            .put("agentScope", "owned_agents_only")
                            .put("hidePreviews", true),
                    ),
                )
                .toString(),
        )
        val loadedTrue = service.loadSnapshot() as M4CResult.Success
        assertTrue(loadedTrue.value.notifications.hidePreviews)
        assertEquals(SettingsAgentAlertScope.OWNED_AGENTS_ONLY, loadedTrue.value.notifications.agentScope)
        assertTrue(SettingsPreviewSuppression.shouldHidePreviews(envId))
        assertEquals("New update from GOAT", SettingsPreviewSuppression.suppressPreviewText(envId, "Secret token 12345"))

        // 2. Host turns hidePreviews OFF and omits the key (Rust skip_serializing_if = "is_false").
        bridge.emitInboundFrame(
            environmentId = envId,
            socketId = socketId,
            rawJson = JSONObject()
                .put("type", "settings")
                .put(
                    "settings",
                    JSONObject().put(
                        "notifications",
                        JSONObject()
                            .put("turnCompleteMode", "always")
                            .put("agentScope", "owned_agents_only"),
                    ),
                )
                .toString(),
        )
        val loadedFalse = service.loadSnapshot() as M4CResult.Success
        assertFalse("Omitted hidePreviews in fresh settings frame must reset to false", loadedFalse.value.notifications.hidePreviews)
        assertFalse(SettingsPreviewSuppression.shouldHidePreviews(envId))
        assertEquals("Visible preview", SettingsPreviewSuppression.suppressPreviewText(envId, "Visible preview"))

        // 3. Toggling hidePreviews ON sends update_settings { notifications: { ...hidePreviews: true, agentScope: owned_agents_only } }.
        val vm = SettingsSuiteViewModel(service)
        vm.load()
        advanceUntilIdle()
        vm.apply(SettingsMutation.Toggle(SettingsControlIds.NOTIFICATIONS_HIDE_PREVIEWS, true))
        advanceUntilIdle()

        val updateCall = sentRpcParams.lastOrNull { it.first == "update_settings" }
        assertNotNull("Expected update_settings RPC call", updateCall)
        val notifPatch = updateCall!!.second.getJSONObject("notifications")
        assertTrue(notifPatch.getBoolean("hidePreviews"))
        assertEquals("owned_agents_only", notifPatch.getString("agentScope"))
        val afterToggle = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.notifications
        assertTrue(afterToggle.hidePreviews)
        assertTrue(SettingsPreviewSuppression.shouldHidePreviews(envId))

        // 4. Refusal routes error into hostDeliveryError without clobbering confirmed state.
        failNextUpdate = true
        vm.apply(SettingsMutation.Toggle(SettingsControlIds.NOTIFICATIONS_HIDE_PREVIEWS, false))
        advanceUntilIdle()
        assertNotNull(vm.uiState.value.hostDeliveryError)
        assertTrue((vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.notifications.hidePreviews)
    }

    @Test
    fun b18_set01_previewServiceTogglesHidePreviews() = runTest(mainDispatcher) {
        val preview = PreviewSettingsSuiteService()
        val vm = SettingsSuiteViewModel(preview)
        vm.load()
        advanceUntilIdle()
        assertFalse((vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.notifications.hidePreviews)

        vm.apply(SettingsMutation.Toggle(SettingsControlIds.NOTIFICATIONS_HIDE_PREVIEWS, true))
        advanceUntilIdle()
        assertTrue((vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.notifications.hidePreviews)
    }

    // ---- B18-SET-02 (#6344): Host modelFavorites Sync ----

    @Test
    fun b18_set02_hostModelFavoriteValidationAnd256CapMatchRustContract() {
        assertTrue(HostModelFavorite.isValidProviderInstanceId("codex"))
        assertTrue(HostModelFavorite.isValidProviderInstanceId("claude_Agent-2"))
        assertFalse(HostModelFavorite.isValidProviderInstanceId(""))
        assertFalse(HostModelFavorite.isValidProviderInstanceId("1codex"))
        assertFalse(HostModelFavorite.isValidProviderInstanceId("a".repeat(65)))
        assertFalse(HostModelFavorite.isValidProviderInstanceId("codex prod"))

        assertTrue(HostModelFavorite.isValidModelId("gpt-5.4"))
        assertTrue(HostModelFavorite.isValidModelId("a".repeat(256)))
        assertFalse(HostModelFavorite.isValidModelId(""))
        assertFalse(HostModelFavorite.isValidModelId(" gpt-5.4"))
        assertFalse(HostModelFavorite.isValidModelId("gpt-5.4\n"))
        assertFalse(HostModelFavorite.isValidModelId("gpt\u0007-5.4"))
        assertFalse(HostModelFavorite.isValidModelId("a".repeat(257)))

        // Repeat star preserves existing order; unstar removes cleanly.
        val initial = listOf(
            HostModelFavorite("codex", "gpt-5.4"),
            HostModelFavorite("claudeAgent", "claude-sonnet-4-6"),
        )
        val afterRepeatStar = HostModelFavorite.applyChanges(
            listOf(
                HostModelFavoriteChange("codex", "gpt-5.4", favorite = true),
                HostModelFavoriteChange("antigravity", "gemini-4-neon", favorite = true),
            ),
            initial,
        ).getOrThrow()
        assertEquals(
            listOf(
                HostModelFavorite("codex", "gpt-5.4"),
                HostModelFavorite("claudeAgent", "claude-sonnet-4-6"),
                HostModelFavorite("antigravity", "gemini-4-neon"),
            ),
            afterRepeatStar,
        )

        // 256 cap: 256 allowed, 257 refused with ExceedsFavoriteLimit.
        val full = (1..256).map { HostModelFavorite("codex", "model-$it") }
        val overCap = HostModelFavorite.applyChanges(
            listOf(HostModelFavoriteChange("codex", "model-257", favorite = true)),
            full,
        )
        assertTrue(overCap.exceptionOrNull() is HostModelFavoriteValidationError.ExceedsFavoriteLimit)

        // >256 changes refused with TooManyChanges.
        val tooManyChanges = (1..257).map { HostModelFavoriteChange("codex", "model-$it", favorite = true) }
        val overChanges = HostModelFavorite.applyChanges(tooManyChanges, emptyList())
        assertTrue(overChanges.exceptionOrNull() is HostModelFavoriteValidationError.TooManyChanges)

        // parseList skips malformed entries, deduplicates preserving first-seen order, caps at 256.
        val rawArray = JSONArray()
            .put("not-an-object")
            .put(JSONObject().put("provider", "1bad").put("model", "m1"))
            .put(JSONObject().put("provider", "codex").put("model", "gpt-5.4"))
            .put(JSONObject().put("provider", "codex").put("model", "gpt-5.4"))
            .put(JSONObject().put("provider", "claudeAgent").put("model", "claude-sonnet-4-6"))
        val parsed = HostModelFavorite.parseList(rawArray)
        assertEquals(
            listOf(
                HostModelFavorite("codex", "gpt-5.4"),
                HostModelFavorite("claudeAgent", "claude-sonnet-4-6"),
            ),
            parsed,
        )
    }

    @Test
    fun b18_set02_unionComposerMirrorPreservesMultiEnvironmentFavorites() {
        ModelPickerFavoritesStore.saveForEnvironment(
            appContext,
            "env-a",
            listOf(HostModelFavorite("codex", "gpt-5.4")),
        )
        ModelPickerFavoritesStore.saveForEnvironment(
            appContext,
            "env-b",
            listOf(HostModelFavorite("claudeAgent", "claude-sonnet-4-6")),
        )

        val union = ModelPickerFavoritesStore.load(appContext)
        assertTrue("Env A star must survive saving Env B", "codex::gpt-5.4" in union)
        assertTrue("Env B star must be present in union", "claudeAgent::claude-sonnet-4-6" in union)

        // Provider-qualified matching in ModelPickerState never cross-contaminates shared slugs like "default".
        ModelPickerFavoritesStore.saveForEnvironment(
            appContext,
            "env-a",
            listOf(HostModelFavorite("codex", "default")),
        )
        val codexDefault = ComposerModelOption("default", "Default", "Codex", emptyList(), emptyList(), providerInstanceId = "codex")
        val piDefault = ComposerModelOption("default", "Default", "Pi", emptyList(), emptyList(), providerInstanceId = "pi")
        val picker = ModelPickerState.open(
            selection = ComposerSelection("default", "Default", "High", "Auto", providerInstanceId = "codex"),
            favoriteModelIds = ModelPickerFavoritesStore.load(appContext),
        )
        assertTrue(picker.isFavorite(codexDefault))
        assertFalse("Shared slug on another provider must not match", picker.isFavorite(piDefault))
    }

    @Test
    fun b18_set02_liveSubscribeSettingsAndSetModelFavoritesRpcSyncAndEmptyOmission() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val envId = "env-b17-favs"
        val sentUpdates = mutableListOf<JSONObject>()
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { req ->
            val params = runCatching { JSONObject(req.paramsJson) }.getOrElse { JSONObject() }
            if (req.method == "update_settings") {
                sentUpdates += params
                val changes = params.optJSONArray("setModelFavorites")
                val nextFavs = JSONArray()
                if (changes != null) {
                    val cur = mutableListOf(HostModelFavorite("codex", "gpt-5.4"))
                    val parsedChanges = (0 until changes.length()).map { i ->
                        val o = changes.getJSONObject(i)
                        HostModelFavoriteChange(o.getString("provider"), o.getString("model"), o.getBoolean("favorite"))
                    }
                    HostModelFavorite.applyChanges(parsedChanges, cur).getOrThrow().forEach { fav ->
                        nextFavs.put(JSONObject().put("provider", fav.provider).put("model", fav.model))
                    }
                }
                val settingsObj = JSONObject()
                if (nextFavs.length() > 0) settingsObj.put("modelFavorites", nextFavs)
                true to JSONObject().put("settings", settingsObj).toString()
            } else {
                true to "{}"
            }
        }
        val (client, socketId) = attachLiveClient(bridge, dispatcher, envId = envId)
        val service = client.settingsSuite as LiveSettingsSuiteService

        // Emit live subscribe_settings frame containing modelFavorites.
        bridge.emitInboundFrame(
            environmentId = envId,
            socketId = socketId,
            rawJson = JSONObject()
                .put("type", "settings")
                .put(
                    "settings",
                    JSONObject().put(
                        "modelFavorites",
                        JSONArray().put(JSONObject().put("provider", "codex").put("model", "gpt-5.4")),
                    ),
                )
                .toString(),
        )

        val loaded = service.loadHostModelFavorites(envId) as M4CResult.Success
        assertEquals(envId, loaded.value.environmentId)
        assertEquals(listOf(HostModelFavorite("codex", "gpt-5.4")), loaded.value.favorites)
        assertTrue("codex::gpt-5.4" in ModelPickerFavoritesStore.load(appContext))

        // Star a second model via setModelFavorites RPC.
        val updated = service.updateHostModelFavorites(
            envId,
            listOf(HostModelFavoriteChange("antigravity", "gemini-4-neon", favorite = true)),
        ) as M4CResult.Success
        assertEquals(
            listOf(
                HostModelFavorite("codex", "gpt-5.4"),
                HostModelFavorite("antigravity", "gemini-4-neon"),
            ),
            updated.value,
        )
        assertEquals(1, sentUpdates.size)
        val sentChanges = sentUpdates.single().getJSONArray("setModelFavorites")
        assertEquals("antigravity", sentChanges.getJSONObject(0).getString("provider"))
        assertEquals("gemini-4-neon", sentChanges.getJSONObject(0).getString("model"))
        assertTrue(sentChanges.getJSONObject(0).getBoolean("favorite"))
        assertTrue("antigravity::gemini-4-neon" in ModelPickerFavoritesStore.load(appContext))

        // Fresh subscribe_settings omitting modelFavorites (Rust skip_serializing_if = "Vec::is_empty") clears stale favorites.
        bridge.emitInboundFrame(
            environmentId = envId,
            socketId = socketId,
            rawJson = JSONObject().put("type", "settings").put("settings", JSONObject()).toString(),
        )
        val cleared = service.loadHostModelFavorites(envId) as M4CResult.Success
        assertTrue("Omitted modelFavorites on present settings frame must read as empty", cleared.value.favorites.isEmpty())
        assertTrue(ModelPickerFavoritesStore.loadForEnvironment(appContext, envId).isEmpty())
    }

    @Test
    fun b18_set02_controllerEnforcesLoadGenerationGuardEnvPinAndPendingReload() = runTest(mainDispatcher) {
        val staleLoadGate = CompletableDeferred<HostModelFavoritesSnapshot>()
        val updateGate = CompletableDeferred<M4CResult<List<HostModelFavorite>>>()
        var loadCalls = 0
        val recordedUpdateEnvs = mutableListOf<String>()

        val initialSnap = HostModelFavoritesSnapshot(
            environmentId = "env-a",
            environmentLabel = "Mac A",
            canWrite = true,
            favorites = emptyList(),
            availableModels = listOf(
                HostModelFavoriteOption("codex", "Codex", "gpt-5.4", "GPT-5.4"),
            ),
        )
        val envBSnap = HostModelFavoritesSnapshot(
            environmentId = "env-b",
            environmentLabel = "Mac B",
            canWrite = true,
            favorites = listOf(HostModelFavorite("claudeAgent", "claude-sonnet-4-6")),
            availableModels = listOf(
                HostModelFavoriteOption("claudeAgent", "Claude", "claude-sonnet-4-6", "Claude Sonnet 4.6"),
            ),
        )

        val fakeService = object : SettingsSuiteService by PreviewSettingsSuiteService(), SettingsBeta17Service {
            override suspend fun loadHostModelFavorites(environmentId: String?): M4CResult<HostModelFavoritesSnapshot> {
                loadCalls += 1
                return when (loadCalls) {
                    1 -> M4CResult.Success(initialSnap)
                    2 -> M4CResult.Success(staleLoadGate.await())
                    else -> M4CResult.Success(envBSnap)
                }
            }

            override suspend fun updateHostModelFavorites(
                environmentId: String,
                changes: List<HostModelFavoriteChange>,
            ): M4CResult<List<HostModelFavorite>> {
                recordedUpdateEnvs += environmentId
                return updateGate.await()
            }
        }

        val controller = SettingsModelFavoritesController(fakeService, this)
        controller.load()
        advanceUntilIdle()
        assertEquals("loadCalls=$loadCalls state=${controller.state.value}", "env-a", controller.state.value.snapshot?.environmentId)

        // Start a slow load (#2), then immediately toggleFavorite before load #2 finishes.
        // toggleFavorite MUST bump loadGeneration so stale load #2 is discarded when it finishes!
        controller.load()
        runCurrent()
        controller.toggleFavorite("codex", "gpt-5.4")
        runCurrent()

        // Optimistic star is visible and saving is in progress.
        assertTrue(controller.state.value.isSaving)
        assertTrue(controller.isFavorite("codex", "gpt-5.4"))
        assertEquals(listOf("env-a"), recordedUpdateEnvs)

        // Calling load() while saving sets pendingReloadAfterSave instead of clobbering.
        controller.load()
        runCurrent()

        // Complete stale load #2 (carrying empty favorites) — must be ignored!
        staleLoadGate.complete(initialSnap)
        runCurrent()
        assertTrue("Stale load must NOT overwrite optimistic star", controller.isFavorite("codex", "gpt-5.4"))

        // Complete update -> confirmed star applied, then pendingReloadAfterSave runs load #3 (env-b).
        updateGate.complete(M4CResult.Success(listOf(HostModelFavorite("codex", "gpt-5.4"))))
        advanceUntilIdle()
        assertFalse(controller.state.value.isSaving)
        assertEquals("env-b", controller.state.value.snapshot?.environmentId)
        assertEquals(3, loadCalls)
    }

    @Test
    fun b18_set02_controllerRollsBackOnErrorAndBlocksReadOnlyWrites() = runTest(mainDispatcher) {
        val readOnlySnap = HostModelFavoritesSnapshot(
            environmentId = "env-ro",
            environmentLabel = "Read Only Mac",
            canWrite = false,
            favorites = listOf(HostModelFavorite("codex", "gpt-5.4")),
            availableModels = emptyList(),
        )
        var updateCount = 0
        val roService = object : SettingsSuiteService by PreviewSettingsSuiteService(), SettingsBeta17Service {
            override suspend fun loadHostModelFavorites(environmentId: String?) = M4CResult.Success(readOnlySnap)
            override suspend fun updateHostModelFavorites(
                environmentId: String,
                changes: List<HostModelFavoriteChange>,
            ): M4CResult<List<HostModelFavorite>> {
                updateCount += 1
                return M4CResult.Failure(M4CServiceError.ValidationFailed("read-only"))
            }
        }
        val roController = SettingsModelFavoritesController(roService, this)
        roController.load()
        advanceUntilIdle()
        // Host-saved favorite not in availableModels still appears in displayOptions.
        assertEquals(1, roController.displayOptions().size)
        assertEquals("gpt-5.4", roController.displayOptions().single().model)

        roController.toggleFavorite("codex", "gpt-5.4")
        advanceUntilIdle()
        assertEquals("Read-only snapshot must not invoke update RPC", 0, updateCount)

        // Writable snapshot whose RPC fails rolls back and shows error message.
        val writableSnap = readOnlySnap.copy(environmentId = "env-rw", canWrite = true)
        val failingService = object : SettingsSuiteService by PreviewSettingsSuiteService(), SettingsBeta17Service {
            override suspend fun loadHostModelFavorites(environmentId: String?) = M4CResult.Success(writableSnap)
            override suspend fun updateHostModelFavorites(
                environmentId: String,
                changes: List<HostModelFavoriteChange>,
            ) = M4CResult.Failure(M4CServiceError.ValidationFailed("Quota exceeded on host."))
        }
        val rwController = SettingsModelFavoritesController(failingService, this)
        rwController.load()
        advanceUntilIdle()
        rwController.toggleFavorite("codex", "gpt-5.4")
        advanceUntilIdle()
        assertTrue("Failed unstar must roll back to starred", rwController.isFavorite("codex", "gpt-5.4"))
        assertEquals("Quota exceeded on host.", rwController.state.value.errorMessage)
    }

    @Test
    fun b18_set02_composerToggleHookDispatchesCanonicalSetModelFavoritesChange() = runTest {
        val dispatched = mutableListOf<HostModelFavoriteChange>()
        ModelPickerFavoritesStore.setHostFavoriteSyncHandlerForTesting { change ->
            dispatched += change
        }
        val option = ComposerModelOption(
            id = "gpt-5.4",
            label = "GPT-5.4",
            provider = "Codex",
            efforts = listOf("High"),
            modes = listOf("Auto"),
            providerInstanceId = "codex",
        )
        val initial = ModelPickerState.open(
            selection = ComposerSelection("gpt-5.4", "GPT-5.4", "High", "Auto", providerInstanceId = "codex"),
        )
        val afterStar = ModelPickerFavoritesStore.toggleAndSync(appContext, initial, listOf(option), option.selectionKey)
        assertTrue(afterStar.isFavorite(option))
        assertEquals(listOf(HostModelFavoriteChange("codex", "gpt-5.4", favorite = true)), dispatched)

        val afterUnstar = ModelPickerFavoritesStore.toggleAndSync(appContext, afterStar, listOf(option), option.selectionKey)
        assertFalse(afterUnstar.isFavorite(option))
        assertEquals(
            listOf(
                HostModelFavoriteChange("codex", "gpt-5.4", favorite = true),
                HostModelFavoriteChange("codex", "gpt-5.4", favorite = false),
            ),
            dispatched,
        )
    }

    @Test
    fun b18_set01_freshIdenticalJsonFrameResetsHidePreviewsBackToFalse() = runTest(mainDispatcher) {
        val envId = "env-b17-notif-reset"
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { req ->
            if (req.method == "update_settings") true to JSONObject().put("settings", JSONObject(req.paramsJson)).toString()
            else true to "{}"
        }
        val (client, socketId) = attachLiveClient(bridge, mainDispatcher, envId = envId)
        val service = client.settingsSuite as LiveSettingsSuiteService

        // Frame 1 omits hidePreviews (false).
        val omittedFrame = JSONObject()
            .put("type", "settings")
            .put("settings", JSONObject().put("notifications", JSONObject().put("turnCompleteMode", "always")))
            .toString()
        bridge.emitInboundFrame(envId, socketId, omittedFrame)
        assertFalse((service.loadSnapshot() as M4CResult.Success).value.notifications.hidePreviews)

        // Phone enables hidePreviews via RPC.
        val toggled = service.apply(SettingsMutation.Toggle(SettingsControlIds.NOTIFICATIONS_HIDE_PREVIEWS, true)) as M4CResult.Success
        assertTrue(toggled.value.notifications.hidePreviews)
        assertTrue(SettingsPreviewSuppression.shouldHidePreviews(envId))

        // Desktop turns hidePreviews OFF and emits a brand new settings frame with the EXACT same JSON as Frame 1.
        bridge.emitInboundFrame(envId, socketId, omittedFrame)
        val afterDesktopOff = service.loadSnapshot() as M4CResult.Success
        assertFalse("Fresh settings frame omitting hidePreviews must reset to false even when JSON matches earlier frame", afterDesktopOff.value.notifications.hidePreviews)
        assertFalse(SettingsPreviewSuppression.shouldHidePreviews(envId))
    }

    @Test
    fun b18_set02_backToBackUpdatesWithoutPushPreserveStarsAndRespect256Cap() = runTest(mainDispatcher) {
        val envId = "env-b17-favs-chain"
        val bridge = FakeNativeClientBridge()
        // Host returns {} without echoing settings so client must track confirmed favorites cleanly.
        bridge.rpcResponder = { true to "{}" }
        val (client, socketId) = attachLiveClient(bridge, mainDispatcher, envId = envId)
        val service = client.settingsSuite as LiveSettingsSuiteService

        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject()
                .put("type", "settings")
                .put("settings", JSONObject().put("modelFavorites", JSONArray().put(JSONObject().put("provider", "codex").put("model", "m1"))))
                .toString(),
        )
        assertEquals(listOf(HostModelFavorite("codex", "m1")), (service.loadHostModelFavorites(envId) as M4CResult.Success).value.favorites)

        val afterB = service.updateHostModelFavorites(envId, listOf(HostModelFavoriteChange("codex", "m2", true))) as M4CResult.Success
        assertEquals(listOf(HostModelFavorite("codex", "m1"), HostModelFavorite("codex", "m2")), afterB.value)

        // Second consecutive star BEFORE any new subscribe_settings push must preserve m2!
        val afterC = service.updateHostModelFavorites(envId, listOf(HostModelFavoriteChange("codex", "m3", true))) as M4CResult.Success
        assertEquals(
            listOf(
                HostModelFavorite("codex", "m1"),
                HostModelFavorite("codex", "m2"),
                HostModelFavorite("codex", "m3"),
            ),
            afterC.value,
        )
        assertEquals(
            setOf("codex::m1", "codex::m2", "codex::m3"),
            ModelPickerFavoritesStore.load(appContext),
        )
    }

    @Test
    fun b18_set02_controllerEnforces256CapClientSideWithoutRpcAndScopeReloads() = runTest(mainDispatcher) {
        val full = (1..256).map { HostModelFavorite("codex", "model-$it") }
        var loadCalls = 0
        var updateCalls = 0
        val capService = object : SettingsSuiteService by PreviewSettingsSuiteService(), SettingsBeta17Service {
            override suspend fun loadHostModelFavorites(environmentId: String?): M4CResult<HostModelFavoritesSnapshot> {
                loadCalls += 1
                return M4CResult.Success(
                    HostModelFavoritesSnapshot(
                        environmentId = "env-cap",
                        environmentLabel = "Cap Host",
                        canWrite = true,
                        favorites = full,
                        availableModels = listOf(HostModelFavoriteOption("codex", "Codex", "model-257", "Model 257")),
                    ),
                )
            }

            override suspend fun updateHostModelFavorites(
                environmentId: String,
                changes: List<HostModelFavoriteChange>,
            ): M4CResult<List<HostModelFavorite>> {
                updateCalls += 1
                return M4CResult.Success(full)
            }
        }
        val vm = SettingsSuiteViewModel(capService)
        vm.modelFavorites.load()
        advanceUntilIdle()
        assertEquals(1, loadCalls)

        // Attempting 257th star must fail client-side without invoking update RPC.
        vm.modelFavorites.toggleFavorite("codex", "model-257")
        advanceUntilIdle()
        assertEquals(0, updateCalls)
        assertTrue(vm.modelFavorites.state.value.errorMessage?.contains("256") == true)

        // Scope change triggers reload on modelFavorites controller.
        vm.setScope(SettingsScope(selectedEnvironmentIds = setOf("env-cap")))
        advanceUntilIdle()
        assertEquals(2, loadCalls)
    }

    // ---- C-Gate R1 Regression Proofs (P0-1, P1-1, P1-2, P1-3, P2-1, P2-4) ----

    @Test
    fun cgateR1_p0_1_cutoverWrapperResolvesLiveBeta17AndInitAttachesComposerBridgeBeforeSettingsOpens() = runTest(mainDispatcher) {
        val envId = "env-cutover-p0"
        val sentMethods = mutableListOf<Pair<String, JSONObject>>()
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { req ->
            sentMethods += req.method to JSONObject(req.paramsJson)
            true to "{}"
        }
        val store = InMemorySecretStore()
        store.putString(
            LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
            JSONArray().put(
                JSONObject()
                    .put("environmentId", envId)
                    .put("label", "Cutover Host")
                    .put("nodeId", "pennode26charbase32abcdefg")
                    .put("remoteNoisePubB64", ApprovalCodec.encode(ByteArray(32) { 0x33 }))
                    .put("deviceId", "phone-dev-cutover")
                    .put("relays", JSONArray().put("wss://relay.example"))
                    .put("direct", JSONArray()),
            ).toString(),
        )
        // Construct LiveGoatCoreClient WITHOUT calling SettingsSuiteViewModelHolder.forClient / LiveSettingsSuiteRuntimeBindings.attach!
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = mainDispatcher,
            applicationContext = appContext,
        )
        runCurrent()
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

        // 1. Composer star BEFORE Settings ever opens dispatches update_settings.setModelFavorites automatically!
        val opt = ComposerModelOption("gpt-5.4", "GPT-5.4", "Codex", listOf("High"), listOf("Auto"), providerInstanceId = "codex")
        val picker = ModelPickerState.open(ComposerSelection("gpt-5.4", "GPT-5.4", "High", "Auto", providerInstanceId = "codex"))
        ModelPickerFavoritesStore.toggleAndSync(appContext, picker, listOf(opt), opt.selectionKey)
        advanceUntilIdle()
        assertTrue(
            "Composer star before opening Settings must dispatch update_settings.setModelFavorites",
            sentMethods.any { it.first == "update_settings" && it.second.has("setModelFavorites") },
        )

        // 2. CutoverGatedGoatCoreClient-style forwarding wrapper (does NOT implement SettingsBeta17Service) resolves live Beta17 service.
        val cutoverLikeWrapper: SettingsSuiteService = object : SettingsSuiteService by client.settingsSuite {}
        assertFalse(cutoverLikeWrapper is SettingsBeta17Service)
        assertNull("Unregistered wrapper must NOT resolve Beta17", LiveSettingsBeta17Registry.resolveBeta17Service(cutoverLikeWrapper))
        LiveSettingsBeta17Registry.registerCutoverWrapperForTesting(cutoverLikeWrapper)
        assertNotNull("Registered cutover wrapper must resolve live Beta17", LiveSettingsBeta17Registry.resolveBeta17Service(cutoverLikeWrapper))
        assertNull("UnconfiguredSettingsSuiteService must still fail closed", LiveSettingsBeta17Registry.resolveBeta17Service(UnconfiguredSettingsSuiteService()))

        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject()
                .put("type", "settings")
                .put("settings", JSONObject().put("modelFavorites", JSONArray().put(JSONObject().put("provider", "codex").put("model", "gpt-5.4"))))
                .toString(),
        )
        val controller = SettingsModelFavoritesController(cutoverLikeWrapper, this)
        controller.load()
        advanceUntilIdle()
        assertEquals(envId, controller.state.value.snapshot?.environmentId)
        assertEquals(listOf(HostModelFavorite("codex", "gpt-5.4")), controller.favorites())
    }

    @Test
    fun cgateR1_p1_1_hidePreviewsFailsClosedWhenUnhydratedAndPersistsOnEmptyRustResponse() = runTest(mainDispatcher) {
        val envId = "env-b17-p1-1"
        val sentRpcs = mutableListOf<String>()
        val bridge = FakeNativeClientBridge()
        // Real Rust host returns empty "{}" on update_settings success.
        bridge.rpcResponder = { req ->
            sentRpcs += req.method
            true to "{}"
        }
        val (client, socketId) = attachLiveClient(bridge, mainDispatcher, envId = envId)
        val service = client.settingsSuite as LiveSettingsSuiteService

        // 1. No host settings frame has arrived yet -> toggle MUST fail closed without sending update_settings!
        val refused = service.apply(SettingsMutation.Toggle(SettingsControlIds.NOTIFICATIONS_HIDE_PREVIEWS, true))
        assertTrue("Unhydrated hidePreviews toggle must fail closed", refused is M4CResult.Failure)
        assertTrue("Must never send update_settings when host notifications are unhydrated", "update_settings" !in sentRpcs)

        // 2. Once settings frame arrives with agentScope=owned_agents_only, toggle writes full preserved payload
        //    and persists hidePreviews=true even when host returns Rust's canonical "{}".
        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject()
                .put("type", "settings")
                .put("settings", JSONObject().put("notifications", JSONObject().put("agentScope", "owned_agents_only")))
                .toString(),
        )
        val saved = service.apply(SettingsMutation.Toggle(SettingsControlIds.NOTIFICATIONS_HIDE_PREVIEWS, true)) as M4CResult.Success
        assertTrue("hidePreviews must persist when host returns {}", saved.value.notifications.hidePreviews)
        assertEquals(SettingsAgentAlertScope.OWNED_AGENTS_ONLY, saved.value.notifications.agentScope)
        assertTrue(SettingsPreviewSuppression.shouldHidePreviews(envId))

        // 3. Preview read-only guard (P2-1).
        val roSnap = SettingsSuiteFixtures.snapshot().let {
            it.copy(notifications = it.notifications.copy(canWriteNotifications = false))
        }
        val roPreview = PreviewSettingsSuiteService(roSnap)
        assertTrue(roPreview.apply(SettingsMutation.Toggle(SettingsControlIds.NOTIFICATIONS_HIDE_PREVIEWS, true)) is M4CResult.Failure)
    }

    @Test
    fun cgateR1_p1_2_emptyOrOfflineSettingsScopeNeverLeaksToUnselectedHost() = runTest(mainDispatcher) {
        val envId = "env-b17-online"
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { true to "{}" }
        val (client, _) = attachLiveClient(bridge, mainDispatcher, envId = envId)
        val service = client.settingsSuite as LiveSettingsSuiteService

        // Default scope (null = All) resolves the connected host.
        assertEquals(envId, service.resolveModelFavoritesTargetEnvId())

        // Empty explicit scope ("no machines selected") MUST return null, never leak active host.
        LiveSettingsSuiteRuntimeBindings.updateScope(SettingsScope(selectedEnvironmentIds = emptySet()))
        assertNull(service.resolveModelFavoritesTargetEnvId())
        assertTrue(service.loadHostModelFavorites() is M4CResult.Failure)

        // Scope selecting only an offline/unconnected machine MUST return null.
        LiveSettingsSuiteRuntimeBindings.updateScope(SettingsScope(selectedEnvironmentIds = setOf("env-offline-other")))
        assertNull(service.resolveModelFavoritesTargetEnvId())
        assertTrue(service.loadHostModelFavorites() is M4CResult.Failure)
    }

    @Test
    fun cgateR1_p1_3_concurrentComposerStarsSerializeUnderEmptyHostResponseAndOfflineRollsBack() = runTest(mainDispatcher) {
        val envId = "env-b17-concurrent"
        val bridge = FakeNativeClientBridge()
        // Leave rpcResponder null initially so RPC #1 stays genuinely in-flight while star #2 is tapped!
        bridge.rpcResponder = null
        val (client, _) = attachLiveClient(bridge, mainDispatcher, envId = envId)
        val opt1 = ComposerModelOption("m1", "M1", "Codex", emptyList(), emptyList(), providerInstanceId = "codex")
        val opt2 = ComposerModelOption("m2", "M2", "Codex", emptyList(), emptyList(), providerInstanceId = "codex")
        val opt3 = ComposerModelOption("m3", "M3", "Codex", emptyList(), emptyList(), providerInstanceId = "codex")
        val models = listOf(opt1, opt2, opt3)
        var picker = ModelPickerState.open(ComposerSelection("m1", "M1", "High", "Auto", providerInstanceId = "codex"))

        // Rapidly star m1 and m2 before RPC #1 finishes (host returns Rust's canonical "{}").
        picker = ModelPickerFavoritesStore.toggleAndSync(appContext, picker, models, opt1.selectionKey)
        picker = ModelPickerFavoritesStore.toggleAndSync(appContext, picker, models, opt2.selectionKey)
        runCurrent()

        // Because updateHostModelFavoritesImpl is Mutex-serialized, ONLY RPC #1 is in-flight right now!
        val firstUpdate = bridge.sentRpcs.filter { it.method == "update_settings" }
        assertEquals("Mutex must serialize concurrent composer stars (only 1 in-flight)", 1, firstUpdate.size)

        // Complete RPC #1 with real Rust "{}" response -> Mutex releases -> RPC #2 dispatches!
        bridge.rpcResponder = { true to "{}" }
        bridge.emitChange(
            NativeClientChange(
                revision = 100L,
                kind = NativeChangeKind.RPC_RESPONSE_RECEIVED,
                environmentId = envId,
                requestId = firstUpdate.single().requestId,
                method = "update_settings",
                ok = true,
                resultJson = "{}",
            ),
        )
        advanceUntilIdle()

        assertEquals(2, bridge.sentRpcs.count { it.method == "update_settings" })
        // Both stars MUST survive (no dropped star from concurrent read-modify-write).
        val afterBoth = ModelPickerFavoritesStore.load(appContext)
        assertTrue("m1 must survive concurrent star under {} response", "codex::m1" in afterBoth)
        assertTrue("m2 must survive concurrent star under {} response", "codex::m2" in afterBoth)

        // Now simulate offline/error failure on starring m3 -> optimistic star MUST roll back!
        bridge.rpcResponder = { false to "offline" }
        ModelPickerFavoritesStore.toggleAndSync(appContext, picker, models, opt3.selectionKey)
        advanceUntilIdle()
        val afterFailedM3 = ModelPickerFavoritesStore.load(appContext)
        assertFalse("Failed composer star must roll back in ModelPickerFavoritesStore", "codex::m3" in afterFailedM3)
        assertTrue("Confirmed m1 must remain after m3 rollback", "codex::m1" in afterFailedM3)
        assertTrue("Confirmed m2 must remain after m3 rollback", "codex::m2" in afterFailedM3)
        assertNotNull(client)
    }

    @Test
    fun cgateR1_p2_4_nullProviderInstanceIdOptionSurvivesHostConfirmationAndUnstar() {
        val previewOption = ComposerModelOption(
            id = "gpt-5.4",
            label = "GPT-5.4",
            provider = "Codex",
            efforts = emptyList(),
            modes = emptyList(),
            providerInstanceId = null,
        )
        ModelPickerFavoritesStore.saveForEnvironment(
            appContext,
            "env-preview",
            listOf(HostModelFavorite("codex", "gpt-5.4")),
        )
        val picker = ModelPickerState.open(
            selection = ComposerSelection("gpt-5.4", "GPT-5.4", "High", "Auto"),
            favoriteModelIds = ModelPickerFavoritesStore.load(appContext),
        )
        assertTrue("Null providerInstanceId option must match host-confirmed codex::gpt-5.4", picker.isFavorite(previewOption))

        val afterUnstar = ModelPickerFavoritesStore.toggleAndSync(appContext, picker, listOf(previewOption), previewOption.selectionKey)
        assertFalse("Unstarring null providerInstanceId option must clear codex::gpt-5.4", afterUnstar.isFavorite(previewOption))
    }
}
