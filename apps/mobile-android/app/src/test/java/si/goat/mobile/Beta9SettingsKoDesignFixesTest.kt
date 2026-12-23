package si.goat.mobile

import android.content.ContextWrapper
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.features.adaptive.AdaptiveShortcutNavProjection
import si.goat.mobile.features.adaptive.adaptiveLauncherShortcutSyncFlow
import si.goat.mobile.features.adaptive.adaptiveRootHubConnectedFlow
import si.goat.mobile.features.adaptive.shortcuts.LauncherShortcutSyncState
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.settings.LiveSettingsSuiteRuntimeBindings
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.SettingsConfirmation
import si.goat.mobile.features.settings.SettingsGoatBotPrefs
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsScope
import si.goat.mobile.features.settings.SettingsSuiteViewModelHolder
import si.goat.mobile.features.settings.SettingsTarget
import si.goat.mobile.features.settings.bot.SettingsGoatBotLogic
import si.goat.mobile.features.settings.bot.SettingsModelChoice
import si.goat.mobile.features.settings.pages.SettingsActionEffect
import si.goat.mobile.features.settings.pages.SettingsControl
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.pages.SettingsPageUi
import si.goat.mobile.features.settings.pages.SettingsPages
import si.goat.mobile.features.settings.settingsActions
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import java.io.File
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.Executors

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta9SettingsKoDesignFixesTest {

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

    private fun TestScope.attachLiveClient(
        bridge: FakeNativeClientBridge,
        dispatcher: kotlinx.coroutines.CoroutineDispatcher,
        envId: String = "env-hub-1",
        label: String = "Mac Studio",
        contextWrapper: android.content.Context = RuntimeEnvironment.getApplication(),
    ): Pair<LiveGoatCoreClient, String> {
        val store = InMemorySecretStore()
        store.putString(
            LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
            JSONArray().put(
                JSONObject()
                    .put("environmentId", envId)
                    .put("label", label)
                    .put("nodeId", "node-$envId")
                    .put("remoteNoisePubB64", ApprovalCodec.encode(ByteArray(32) { 0x11 }))
                    .put("deviceId", "phone-dev-b9")
                    .put("relays", JSONArray().put("wss://relay.example"))
                    .put("direct", JSONArray()),
            ).toString(),
        )
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            applicationContext = contextWrapper,
        )
        runCurrent()
        SettingsSuiteViewModelHolder().forClient(client, contextWrapper)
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
                .put("label", label)
                .put("phoneId", "phone-local-b9")
                .put(
                    "hello",
                    JSONObject()
                        .put("protocolVersion", 2)
                        .put("hostVersion", "2.6.0")
                        .put("capabilities", JSONArray().put("host_memory").put("goat_bot_home")),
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

    @Test
    fun p0_6_botModelPickerAndBackupConfirmationsSendCanonicalSlugNotDisplayLabel() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { _ -> true to "{}" }
        val (client, socketId) = attachLiveClient(bridge, dispatcher)

        bridge.emitInboundFrame(
            "env-hub-1",
            socketId,
            JSONObject()
                .put("type", "providers")
                .put(
                    "providers",
                    JSONArray()
                        .put(
                            JSONObject()
                                .put("instanceId", "claude")
                                .put("driver", "claude")
                                .put("displayName", "Claude")
                                .put("enabled", true)
                                .put(
                                    "probe",
                                    JSONObject()
                                        .put("installed", true)
                                        .put("status", "ready")
                                        .put(
                                            "models",
                                            JSONArray()
                                                .put(JSONObject().put("slug", "claude-opus-4").put("name", "Claude Opus 4"))
                                                .put(JSONObject().put("slug", "claude-sonnet-4").put("name", "Claude Sonnet 4")),
                                        ),
                                ),
                        )
                        .put(
                            JSONObject()
                                .put("instanceId", "codex")
                                .put("driver", "codex")
                                .put("displayName", "Codex")
                                .put("enabled", true)
                                .put(
                                    "probe",
                                    JSONObject()
                                        .put("installed", true)
                                        .put("status", "ready")
                                        .put(
                                            "models",
                                            JSONArray().put(JSONObject().put("slug", "gpt-5").put("name", "GPT-5")),
                                        ),
                                ),
                        ),
                )
                .toString(),
        )
        bridge.emitInboundFrame("env-hub-1", socketId, JSONObject().put("type", "cards_reset").put("subId", "s1").toString())
        bridge.emitInboundFrame(
            "env-hub-1",
            socketId,
            JSONObject()
                .put("type", "bot_changed")
                .put("subId", "s1")
                .put(
                    "bot",
                    JSONObject()
                        .put("botId", "goat")
                        .put("role", "main")
                        .put("name", "GOAT Bot")
                        .put("sessionThreadId", "thr-bot-main")
                        .put("defaultModelSelection", JSONObject().put("instanceId", "claude").put("model", "claude-opus-4")),
                )
                .toString(),
        )
        bridge.emitInboundFrame("env-hub-1", socketId, JSONObject().put("type", "cards_caught_up").put("subId", "s1").toString())
        runCurrent()

        val snap = (client.settingsSuite.loadSnapshot() as M4CResult.Success).value
        val page = SettingsPages.build(SettingsRoute.GOAT_BOT, snap, SettingsPageUi())
        val allowConfirm = page.sections
            .flatMap { it.controls }
            .filterIsInstance<SettingsControl.Action>()
            .mapNotNull { (it.effect as? SettingsActionEffect.Confirm)?.confirmation as? SettingsConfirmation.AllowBackupModel }
            .firstOrNull { it.provider == "codex" }

        assertNotNull("Expected cross-provider AllowBackupModel confirmation", allowConfirm)
        assertEquals("Canonical slug must be sent, not display label 'GPT-5'", "gpt-5", allowConfirm!!.model)
        assertTrue("Confirmation title should stay human-readable", allowConfirm.title.contains("GPT-5"))

        bridge.sentRpcs.clear()
        client.settingsSuite.apply(SettingsMutation.RunConfirmed(allowConfirm))
        val updateBotRpc = bridge.sentRpcs.last { it.method == "update_bot" }
        val fallbackModel = JSONObject(updateBotRpc.paramsJson)
            .getJSONArray("approvedFallbacks")
            .getJSONObject(0)
            .getJSONObject("selection")
            .getString("model")
        assertEquals("update_bot approvedFallbacks must send canonical slug", "gpt-5", fallbackModel)

        // Screen-layer helpers called by SettingsAutomationGoatBotScreen.kt:296,392,399
        val sonnetChoice = snap.goatBot.modelChoices.first { it.canonicalModelId == "claude-sonnet-4" }
        val gptChoice = snap.goatBot.modelChoices.first { it.canonicalModelId == "gpt-5" }
        val ollamaChoice = SettingsModelChoice(id = "ollama:llama3.2:latest", label = "Llama 3.2 Latest", provider = "ollama")
        assertEquals("llama3.2:latest", ollamaChoice.canonicalModelId)

        val selectMut = SettingsGoatBotLogic.selectBotModelMutation(sonnetChoice)
        assertEquals("claude-sonnet-4", selectMut.model)
        assertEquals("claude", selectMut.provider)

        val addBackupMut = SettingsGoatBotLogic.addBackupModelMutation(sonnetChoice)
        assertEquals("claude-sonnet-4", addBackupMut.model)
        assertEquals("claude:claude-sonnet-4", addBackupMut.id)

        val crossConfirm = SettingsGoatBotLogic.allowBackupModelConfirmation("GOAT Bot", gptChoice, "claude")
        assertEquals("gpt-5", crossConfirm.model)
        assertEquals("GPT-5", crossConfirm.modelLabel)
        assertEquals("Let GOAT Bot use GPT-5 on codex?", crossConfirm.title)

        // SelectBotModel RPC sends canonical slug even if invoked with choice
        bridge.sentRpcs.clear()
        client.settingsSuite.apply(selectMut)
        val selectRpc = bridge.sentRpcs.last { it.method == "update_bot" }
        assertEquals(
            "claude-sonnet-4",
            JSONObject(selectRpc.paramsJson).getJSONObject("defaultModelSelection").getString("model"),
        )

        // Display label lookup resolves slug back to friendly UI label
        assertEquals(
            "Claude Sonnet 4",
            SettingsGoatBotLogic.displayModelLabel(
                SettingsGoatBotPrefs(model = "claude-sonnet-4", modelChoices = snap.goatBot.modelChoices),
            ),
        )
    }

    @Test
    fun p0_8_hydrateBotsBlocksNotReadyPoolOwnerAsWellAsNonHubPeers() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { _ -> true to JSONObject().put("bots", JSONArray()).toString() }
        val (client, socketId) = attachLiveClient(bridge, dispatcher)

        bridge.emitInboundFrame(
            "env-hub-1",
            socketId,
            JSONObject()
                .put("type", "host_status")
                .put("contractsVersion", 14)
                .put(
                    "poolOwner",
                    JSONObject()
                        .put("clusterId", "cluster-1")
                        .put("generation", "1")
                        .put("rosterRevision", "3")
                        .put("nodeId", "hub-node-9")
                        .put("phase", "preparing")
                        .put("roster", JSONObject().put("goat", "goat")),
                )
                .put("poolMain", JSONObject().put("botId", "goat").put("nodeId", "hub-node-9"))
                .toString(),
        )
        bridge.emitInboundFrame(
            "env-hub-1",
            socketId,
            JSONObject()
                .put("type", "fleet_summary")
                .put(
                    "machines",
                    JSONArray()
                        .put(JSONObject().put("nodeId", "env-hub-1").put("name", "Mac Studio").put("state", "online").put("isLocal", true))
                        .put(JSONObject().put("nodeId", "hub-node-9").put("name", "Pool Hub").put("state", "online").put("isLocal", false)),
                )
                .toString(),
        )
        runCurrent()

        try {
            bridge.sentRpcs.clear()
            LiveSettingsSuiteRuntimeBindings.updateScope(SettingsScope(selectedEnvironmentIds = setOf("hub-node-9")))
            client.settingsSuite.loadSnapshot()
            assertFalse(
                "Preparing (non-ready) Pool Hub must NOT receive list_bots",
                bridge.sentRpcs.any { it.method == "list_bots" },
            )
        } finally {
            LiveSettingsSuiteRuntimeBindings.updateScope(SettingsScope())
        }
    }

    @Test
    fun p0_9_adaptiveWorkspaceRootNarrowProjectionsSuppressTwentyHostTickStorms() = runTest {
        val hosts = (1..20).map { i ->
            HostConnectionSummary(
                id = "env-$i",
                name = "Host $i",
                routeKind = ConnectionRouteKind.PEN_RELAY,
                endpointSummary = "10.0.0.$i",
                isActive = i == 1,
                isOnline = true,
                activeThreadCount = 3,
            )
        }
        val activeThread = ThreadSummary(
            id = "thr-open",
            title = "Active thread",
            projectName = "goat",
            environmentName = "Host 1",
            updatedRelativeLabel = "now",
            environmentId = "env-1",
            lastMessagePreview = "Streaming chunk 0",
            updatedEpochMs = 1_000L,
            isRunning = true,
            needsAttention = false,
        )
        val initial = WorkspaceSnapshot(
            connectionState = CoreConnectionState.Connected("env-1", "Host 1", "Pen"),
            activeEnvironmentName = "Host 1",
            accountInitial = "G",
            needsYouCount = 0,
            bots = emptyList(),
            threads = listOf(activeThread),
            inboxItems = emptyList(),
            librarySections = emptyList(),
            hosts = hosts,
        )
        val workspaceFlow = MutableStateFlow(initial)
        val navFlow = MutableStateFlow(
            AdaptiveShortcutNavProjection(
                topRoute = GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env-1", "thr-open"))),
                includeNewTask = true,
                includeThreads = true,
            ),
        )

        val hubEmissions = mutableListOf<Boolean>()
        val shortcutEmissions = mutableListOf<LauncherShortcutSyncState>()
        val hubJob = backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) {
            workspaceFlow.adaptiveRootHubConnectedFlow().collect { hubEmissions.add(it) }
        }
        val shortcutJob = backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) {
            adaptiveLauncherShortcutSyncFlow(navFlow, workspaceFlow).collect { shortcutEmissions.add(it) }
        }
        runCurrent()

        // Emit 50 rapid 20-host workspace ticks (streaming previews, background threads, attention deltas)
        repeat(50) { tick ->
            workspaceFlow.value = initial.copy(
                needsYouCount = tick % 5,
                threads = listOf(
                    activeThread.copy(lastMessagePreview = "Streaming chunk ${tick + 1}", updatedEpochMs = 1_000L + tick),
                    ThreadSummary(
                        id = "thr-bg-$tick",
                        title = "Background task $tick",
                        projectName = "goat",
                        environmentName = "Host ${(tick % 20) + 1}",
                        updatedRelativeLabel = "now",
                        environmentId = "env-${(tick % 20) + 1}",
                        lastMessagePreview = "tick $tick",
                        updatedEpochMs = 2_000L + tick,
                        isRunning = true,
                        needsAttention = tick % 2 == 0,
                    ),
                ),
            )
        }
        runCurrent()

        assertEquals("20-host ticks must NOT re-emit hubConnected", listOf(true), hubEmissions)
        assertEquals("Unrelated ticks must NOT re-emit launcher shortcut sync state", 1, shortcutEmissions.size)

        // Changing the active thread title DOES emit a fresh shortcut state, still without re-emitting hubConnected
        workspaceFlow.value = initial.copy(threads = listOf(activeThread.copy(title = "Renamed thread")))
        runCurrent()
        assertEquals(listOf(true), hubEmissions)
        assertEquals(2, shortcutEmissions.size)
        assertEquals("Renamed thread", shortcutEmissions.last().activeThread?.title)

        // Dropping all hosts DOES flip hubConnected to false
        workspaceFlow.value = initial.copy(hosts = emptyList())
        runCurrent()
        assertEquals(listOf(true, false), hubEmissions)

        hubJob.cancel()
        shortcutJob.cancel()
    }

    @Test
    fun p0_8_hydrateBotsFromHostGuardsNonHubRemotePeersAgainstLocalUiOnlyListBots() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { req ->
            when (req.method) {
                "list_bots" -> true to JSONObject().put("bots", JSONArray()).toString()
                else -> true to "{}"
            }
        }
        val (client, socketId) = attachLiveClient(bridge, dispatcher)

        bridge.emitInboundFrame(
            "env-hub-1",
            socketId,
            JSONObject()
                .put("type", "host_status")
                .put("contractsVersion", 14)
                .put(
                    "poolOwner",
                    JSONObject()
                        .put("clusterId", "cluster-1")
                        .put("generation", "1")
                        .put("rosterRevision", "3")
                        .put("nodeId", "hub-node-9")
                        .put("phase", "ready")
                        .put("roster", JSONObject().put("goat", "goat")),
                )
                .put("poolMain", JSONObject().put("botId", "goat").put("nodeId", "hub-node-9"))
                .toString(),
        )
        bridge.emitInboundFrame(
            "env-hub-1",
            socketId,
            JSONObject()
                .put("type", "fleet_summary")
                .put(
                    "machines",
                    JSONArray()
                        .put(JSONObject().put("nodeId", "env-hub-1").put("name", "Mac Studio").put("state", "online").put("isLocal", true))
                        .put(JSONObject().put("nodeId", "hub-node-9").put("name", "Pool Hub").put("state", "online").put("isLocal", false))
                        .put(JSONObject().put("nodeId", "peer-worker-7").put("name", "Worker Peer").put("state", "online").put("isLocal", false)),
                )
                .toString(),
        )
        runCurrent()

        try {
            // Non-Hub remote peer must NEVER receive LocalUiOnly list_bots
            bridge.sentRpcs.clear()
            LiveSettingsSuiteRuntimeBindings.updateScope(SettingsScope(selectedEnvironmentIds = setOf("peer-worker-7")))
            client.settingsSuite.loadSnapshot()
            assertFalse(
                "Non-Hub remote peer 'peer-worker-7' must NEVER receive LocalUiOnly list_bots! Sent: ${bridge.sentRpcs.map { it.method to it.paramsJson }}",
                bridge.sentRpcs.any { it.method == "list_bots" },
            )

            // Active Ready Pool Hub remote peer IS admitted for list_bots { machine: { nodeId: "hub-node-9" } }
            bridge.sentRpcs.clear()
            LiveSettingsSuiteRuntimeBindings.updateScope(SettingsScope(selectedEnvironmentIds = setOf("hub-node-9")))
            client.settingsSuite.loadSnapshot()
            assertTrue(
                "Active Ready Pool Hub 'hub-node-9' should still be allowed to dispatch list_bots",
                bridge.sentRpcs.any {
                    it.method == "list_bots" &&
                        JSONObject(it.paramsJson).optJSONObject("machine")?.optString("nodeId") == "hub-node-9"
                },
            )
        } finally {
            LiveSettingsSuiteRuntimeBindings.updateScope(SettingsScope())
        }
    }

    @Test
    fun p0_9_cacheDirWalkAndRecursiveDeleteRunOffCallerThreadOnIoDispatcher() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { _ -> true to "{}" }
        val appContext = RuntimeEnvironment.getApplication()
        val tempCacheRoot = File(appContext.cacheDir, "b9-cache-io-test-${System.nanoTime()}").apply {
            mkdirs()
            File(this, "rich-content-shares").apply { mkdirs(); File(this, "a.bin").writeBytes(ByteArray(2048)) }
            File(this, "goat-bot-paste").apply { mkdirs(); File(this, "b.bin").writeBytes(ByteArray(1024)) }
        }
        val cacheDirAccessThreads = CopyOnWriteArrayList<String>()
        val trackingContext = object : ContextWrapper(appContext) {
            override fun getApplicationContext(): android.content.Context = this
            override fun getCacheDir(): File {
                cacheDirAccessThreads.add(Thread.currentThread().name)
                return tempCacheRoot
            }
        }
        val (client, _) = attachLiveClient(bridge, dispatcher, contextWrapper = trackingContext)
        val callerExecutor = Executors.newSingleThreadExecutor { r -> Thread(r, "b9-fake-main-thread") }
        val callerDispatcher = callerExecutor.asCoroutineDispatcher()
        try {
            cacheDirAccessThreads.clear()
            withContext(callerDispatcher) {
                client.settingsSuite.loadSnapshot()
                client.settingsSuite.apply(
                    SettingsMutation.RunConfirmed(SettingsConfirmation.ClearEnvironmentCache("env-hub-1", "Mac Studio")),
                )
                client.settingsSuite.apply(
                    SettingsMutation.RunConfirmed(SettingsConfirmation.ClearAllCaches),
                )
            }
            assertTrue("Expected cacheDir to be accessed during snapshot + clear", cacheDirAccessThreads.isNotEmpty())
            assertTrue(
                "Recursive cacheDir walk/delete must run on Dispatchers.IO, never caller thread! Observed threads: $cacheDirAccessThreads",
                cacheDirAccessThreads.none { it == "b9-fake-main-thread" },
            )
            assertFalse("Shared copies should be deleted", File(tempCacheRoot, "rich-content-shares/a.bin").exists())
            assertTrue("Images pasted into an unsent draft must survive", File(tempCacheRoot, "goat-bot-paste/b.bin").exists())
        } finally {
            callerExecutor.shutdownNow()
            tempCacheRoot.deleteRecursively()
        }
    }

    @Test
    fun p1_settingsActionsDeduplicatesRepeatedRouteNavigation() {
        val registry = GoatDestinationRegistry().apply {
            register(GoatRouteName.Settings) {}
            register(GoatRouteName.SettingsAccount) {}
            register(GoatRouteName.SettingsAccountDelete) {}
            register(GoatRouteName.SettingsMemory) {}
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
        val actions = settingsActions(navigator) {}

        assertTrue(navigator.openSettings(checkNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsAccount))))
        // Rapid double-tap on the already-open SettingsAccount target must NOT push a duplicate entry
        actions.open(SettingsTarget.Page(SettingsRoute.ACCOUNT))
        assertEquals(
            listOf(GoatRouteName.Settings, GoatRouteName.SettingsAccount),
            navigator.stack.map { it.route.name },
        )

        // Navigating to a different child route still pushes normally
        actions.open(SettingsTarget.Page(SettingsRoute.ACCOUNT_DELETE))
        assertEquals(
            listOf(GoatRouteName.Settings, GoatRouteName.SettingsAccount, GoatRouteName.SettingsAccountDelete),
            navigator.stack.map { it.route.name },
        )

        // Switching params on same route name updates top entry in place without duplicating
        actions.open(SettingsTarget.Page(SettingsRoute.MEMORY, "env-1"))
        actions.open(SettingsTarget.Page(SettingsRoute.MEMORY, "env-2"))
        assertEquals(1, navigator.stack.count { it.route.name == GoatRouteName.SettingsMemory })
    }

    @Test
    fun p1_typographyTokensMeetHangulLineHeightFloor() {
        val typography = GoatTokens.TypographySet
        val allStyles = listOf(
            "TypographySet.headlineSmall" to typography.headlineSmall,
            "TypographySet.titleLarge" to typography.titleLarge,
            "TypographySet.titleMedium" to typography.titleMedium,
            "TypographySet.bodyLarge" to typography.bodyLarge,
            "TypographySet.bodyMedium" to typography.bodyMedium,
            "TypographySet.bodySmall" to typography.bodySmall,
            "TypographySet.labelLarge" to typography.labelLarge,
            "TypographySet.labelMedium" to typography.labelMedium,
            "TypographySet.labelSmall" to typography.labelSmall,
            "GoatTokens.TabularNumericStyle" to GoatTokens.TabularNumericStyle,
            "GoatTokens.MonoStyle" to GoatTokens.MonoStyle,
            "GoatType.HeaderTitle" to GoatType.HeaderTitle,
            "GoatType.SectionTitle" to GoatType.SectionTitle,
            "GoatType.RowTitle" to GoatType.RowTitle,
            "GoatType.Body" to GoatType.Body,
            "GoatType.Caption" to GoatType.Caption,
            "GoatType.Badge" to GoatType.Badge,
            "GoatType.Pill" to GoatType.Pill,
            "GoatType.Mono" to GoatType.Mono,
            "GoatType.Chip" to GoatType.Chip,
            "GoatType.DockLabel" to GoatType.DockLabel,
            "GoatType.DockComposer" to GoatType.DockComposer,
            "GoatType.Segment" to GoatType.Segment,
            "GoatType.Input" to GoatType.Input,
            "GoatType.Avatar" to GoatType.Avatar,
        )
        allStyles.forEach { (name, style) ->
            assertTrue("$name fontSize ${style.fontSize} must be >= 12.sp", style.fontSize >= 12.sp)
            val ratio = style.lineHeight.value / style.fontSize.value
            assertTrue(
                "$name lineHeight/fontSize ratio ${"%.3f".format(ratio)} (${style.lineHeight}/${style.fontSize}) clips Hangul (< 1.35x)",
                ratio >= 1.35f,
            )
        }
    }

    @Test
    fun p1_koreanLocalePromotesEmphasisWeightsToSemiBoldAndClearsNegativeTracking() {
        val ko = Locale.KOREAN
        val koRegion = Locale.forLanguageTag("ko-KR")
        val en = Locale.US

        assertTrue(GoatTokens.isKoreanLocale(ko))
        assertTrue(GoatTokens.isKoreanLocale(koRegion))
        assertFalse(GoatTokens.isKoreanLocale(en))

        assertEquals(FontWeight.SemiBold, GoatTokens.emphasisWeight(FontWeight.Medium, ko))
        assertEquals(FontWeight.Normal, GoatTokens.emphasisWeight(FontWeight.Normal, ko))
        assertEquals(FontWeight.Medium, GoatTokens.emphasisWeight(FontWeight.Medium, en))

        val koTypography = GoatTokens.typographyForLocale(ko)
        assertEquals(FontWeight.SemiBold, koTypography.headlineSmall.fontWeight)
        assertEquals(0.sp, koTypography.headlineSmall.letterSpacing)
        assertEquals(FontWeight.SemiBold, koTypography.labelLarge.fontWeight)
        assertEquals(FontWeight.SemiBold, koTypography.labelMedium.fontWeight)
        assertEquals(FontWeight.SemiBold, koTypography.labelSmall.fontWeight)
        assertEquals(FontWeight.Normal, koTypography.bodyLarge.fontWeight)

        val enTypography = GoatTokens.typographyForLocale(en)
        assertEquals(FontWeight.Medium, enTypography.labelLarge.fontWeight)
        assertEquals(FontWeight.Medium, enTypography.labelMedium.fontWeight)

        val koScale = GoatType.scaleForLocale(ko)
        assertEquals(FontWeight.SemiBold, koScale.rowTitle.fontWeight)
        assertEquals(FontWeight.SemiBold, koScale.pill.fontWeight)
        assertEquals(FontWeight.SemiBold, koScale.chip.fontWeight)
        assertEquals(FontWeight.SemiBold, koScale.segment.fontWeight)
        assertEquals(FontWeight.SemiBold, koScale.badge.fontWeight)
        assertEquals(FontWeight.Normal, koScale.body.fontWeight)

        val enScale = GoatType.scaleForLocale(en)
        assertEquals(FontWeight.Medium, enScale.rowTitle.fontWeight)
        assertEquals(FontWeight.Medium, enScale.pill.fontWeight)
    }
}
