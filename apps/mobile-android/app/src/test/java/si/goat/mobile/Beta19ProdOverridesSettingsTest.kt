package si.goat.mobile

import android.app.Application
import android.content.Context
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.unit.dp
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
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
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import android.os.Looper
import java.time.Duration
import si.goat.mobile.features.prs.PullRequestRoutingPermissions
import si.goat.mobile.features.settings.earlierPullRequestRoutingImpl
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.persistence.HotShellOverlayGoatCoreClient
import si.goat.mobile.core.push.LiveFcmPushController
import si.goat.mobile.core.push.LivePushGateway
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientHostConnector
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntimeSocketLifecycle
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.LiveBotAvatarCache
import si.goat.mobile.features.devtools.LiveThreadsTerminalsStore
import si.goat.mobile.features.settings.LiveSettingsBeta17Registry
import si.goat.mobile.features.settings.LiveSettingsSuiteService
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settings.SettingsAccountPlan
import si.goat.mobile.features.settings.SettingsAccountState
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsArchivedThread
import si.goat.mobile.features.settings.SettingsBeta16Controller
import si.goat.mobile.features.settings.SettingsBeta16Service
import si.goat.mobile.features.settings.SettingsBeta17Service
import si.goat.mobile.features.settings.SettingsConfirmation
import si.goat.mobile.features.settings.SettingsEnvironment
import si.goat.mobile.features.settings.SettingsEnvironmentKind
import si.goat.mobile.features.settings.SettingsGoatBotPrefs
import si.goat.mobile.features.settings.SettingsMachine
import si.goat.mobile.features.settings.SettingsMemoryItem
import si.goat.mobile.features.settings.SettingsPullRequestRouting
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.SettingsTarget
import si.goat.mobile.features.settings.account.PR_ROUTING_CONTROL_PREFIX
import si.goat.mobile.features.settings.archive.SettingsArchiveScreen
import si.goat.mobile.features.settings.bot.SettingsGoatBotScreen
import si.goat.mobile.features.settings.machines.SettingsMachinesScreen
import si.goat.mobile.features.settings.memory.MemoryRemovedBackup
import si.goat.mobile.features.settings.memory.MemoryUndoResult
import si.goat.mobile.features.settings.memory.SettingsMemoryV2Config
import si.goat.mobile.features.settings.memory.SettingsMemoryV2ConfigPatch
import si.goat.mobile.features.settings.memory.SettingsMemoryV2FileDraft
import si.goat.mobile.features.settings.memory.SettingsMemoryV2HistoryFilter
import si.goat.mobile.features.settings.memory.SettingsMemoryV2HistoryRun
import si.goat.mobile.features.settings.notifications.SettingsAgentAlertScope
import si.goat.mobile.features.settings.pages.ServerWorktreeSubmodules
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation
import java.util.concurrent.ConcurrentHashMap

/**
 * Red-first verification suite for Android Beta .19 P0 Lane AND-19B:
 * - S1-P0-11: CutoverGatedGoatCoreClientDelegates.settingsSuite implements SettingsBeta16Service + SettingsBeta17Service
 * - S1-P0-12: setEnvironmentEnabled + HostConnector endpoint edits redial even from disconnected state
 * - S1-P0-13: Non-hidePreviews notification writes hydrate host settings before writing (no clobber, fail-closed)
 * - S1-P1-14: Desktop-managed SERVER_* controls fail closed (no snap-back/volatile writes) & local device prefs persist
 * - S1-P1-15: Memory V2 revert/save/config/undo race hardening & direct-only (zero relayed LocalUiOnly)
 * - S1-P1-16: Confirmed-only resetSession/resetBotMemory banners & standing instructions in UpdateBotProfile
 * - S2-P1-13 + S2-P2-6: SettingsArchiveScreen Pull-to-Refresh & Korean localization
 * - S2-P1-14: SettingsMachinesScreen Korean localization
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [32], application = Application::class)
class Beta19ProdOverridesSettingsTest {

    private val context = ApplicationProvider.getApplicationContext<Context>()

    private fun testAccount() = SettingsAccountState(
        signedIn = true,
        displayName = "Jun",
        email = "jun@example.com",
        accountId = "acc-1",
        providerLabel = "Google",
        plan = SettingsAccountPlan.FREE,
        meshBound = true,
        machineName = "Mac Studio",
        deletionPending = false,
        activeRunsCount = 0,
    )

    @Before
    fun setUp() {
        LiveSettingsBeta17Registry.resetForTesting()
        context.getSharedPreferences("goat2_settings_local_prefs", Context.MODE_PRIVATE).edit().clear().commit()
    }

    @After
    fun tearDown() {
        LiveSettingsBeta17Registry.resetForTesting()
        runCatching { Dispatchers.resetMain() }
    }

    // ---- S1-P0-11: Prod CutoverGated + HotShellOverlay settingsSuite implements Beta16 + Beta17 ----

    @Test
    fun s1p011_cutoverGatedAndHotShellSettingsSuiteImplementBeta16AndBeta17() = runTest {
        val bridge = FakeNativeClientBridge()
        val cutoverState = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.Running)
        var lazyLive: LiveGoatCoreClient? = null
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            cutoverState = cutoverState,
            underlyingProvider = {
                lazyLive ?: LiveGoatCoreClient(
                    penChannel = PenChannel.RELEASE,
                    bridge = bridge,
                    ioDispatcher = Dispatchers.Unconfined,
                    alertContext = context,
                ).also { lazyLive = it }
            },
            scope = backgroundScope,
            ioDispatcher = Dispatchers.Unconfined,
        )
        val overlay = HotShellOverlayGoatCoreClient(
            gated = gated,
            cutoverState = cutoverState,
            hotShellWorkspace = MutableStateFlow(null),
            scope = backgroundScope,
            dispatcher = Dispatchers.Unconfined,
        )

        assertTrue(
            "CutoverGatedGoatCoreClient.settingsSuite must implement SettingsBeta16Service",
            gated.settingsSuite is SettingsBeta16Service,
        )
        assertTrue(
            "CutoverGatedGoatCoreClient.settingsSuite must implement SettingsBeta17Service",
            gated.settingsSuite is SettingsBeta17Service,
        )
        assertTrue(
            "HotShellOverlayGoatCoreClient.settingsSuite must implement SettingsBeta16Service",
            overlay.settingsSuite is SettingsBeta16Service,
        )
        assertTrue(
            "HotShellOverlayGoatCoreClient.settingsSuite must implement SettingsBeta17Service",
            overlay.settingsSuite is SettingsBeta17Service,
        )

        val beta16 = overlay.settingsSuite as SettingsBeta16Service
        val preCutover = beta16.loadServerControls("env-1")
        assertTrue(
            "Pre-cutover Beta16 call must fail closed as Offline",
            preCutover is M4CResult.Failure && preCutover.error is M4CServiceError.Offline,
        )

        cutoverState.value = CutoverMigrationState.NoLegacyData
        val controller = SettingsBeta16Controller(overlay.settingsSuite, this)
        controller.loadServerControls("env-1")
        advanceUntilIdle()
        assertFalse(
            "Post-cutover SettingsBeta16Controller must NOT report 'Server controls unavailable.'",
            controller.state.value.serverControlsError?.contains("unavailable", ignoreCase = true) == true,
        )
    }

    // ---- S1-P0-12: setEnvironmentEnabled + HostConnector endpoint edits redial even when disconnected ----

    @Test
    fun s1p012_endpointEditRedialsDisconnectedEnabledHostAndReEnableUpdatesHostList() = runTest {
        val harness = createHostConnectorHarness()
        try {
            harness.pairing.upsertCloudAdmittedHost(
                environmentId = "env-mac",
                nodeId = "node-mac",
                label = "Mac Studio",
                remoteNoisePubB64 = "pk-mac",
                deviceId = "dev-1",
                relays = listOf("https://relay.goat.si"),
                direct = listOf("10.0.0.5:47022"),
            )
            harness.runtime.activeEnvironmentId = "env-mac"
            harness.runtime.rebuildHostList()

            assertFalse(harness.runtime.isConnected("env-mac"))
            assertFalse(harness.runtime.hasPendingSocket("env-mac"))
            val socketsBefore = harness.bridge.openedManagedSockets.size

            val updateRes = harness.connector.updateHost("env-mac", "Mac Studio", "100.64.1.20:47022")
            assertEquals(CoreActionResult.Accepted, updateRes)
            assertTrue(
                "Editing endpoint URL on disconnected enabled host must trigger an immediate dial",
                harness.bridge.openedManagedSockets.size > socketsBefore &&
                    harness.bridge.openedManagedSockets.last().first == "env-mac",
            )
            assertTrue(
                "New direct address must be dialed",
                harness.bridge.openedManagedSockets.last().second.direct.any { it.contains("100.64.1.20") },
            )

            val disableRes = harness.settings.setEnvironmentEnabled("env-mac", false)
            assertTrue("Disable host must succeed", disableRes is M4CResult.Success)
            assertFalse((disableRes as M4CResult.Success).value.enabled)

            val enableRes = harness.settings.setEnvironmentEnabled("env-mac", true)
            assertTrue("Re-enable host must succeed", enableRes is M4CResult.Success)
            assertTrue((enableRes as M4CResult.Success).value.enabled)
        } finally {
            harness.runtime.scope.cancel()
        }
    }

    // ---- S1-P0-13: Non-hidePreviews notification writes hydrate host settings before writing ----

    @Test
    fun s1p013_nonHidePreviewsNotificationWritesHydrateBeforeWriteAndFailClosedWhenMissing() = runTest {
        val harness = createHostConnectorHarness()
        try {
            val sockId = harness.connectDirectHost("env-mac", "Mac Studio")

            // Case 1: Host NEVER returns settings on subscribe_settings -> fail closed, ZERO update_settings sent!
            harness.bridge.sentRpcs.clear()
            val failQuiet = harness.settings.apply(SettingsMutation.Toggle(SettingsControlIds.NOTIFICATIONS_QUIET, true))
            assertTrue("Quiet hours toggle must fail closed if host settings never hydrate", failQuiet is M4CResult.Failure)
            assertTrue(
                "No update_settings RPC may be sent before host settings hydrate",
                harness.bridge.sentRpcs.none { it.method == "update_settings" },
            )

            val failScope = harness.settings.setAgentAlertScope(SettingsAgentAlertScope.OWNED_AGENTS_ONLY)
            assertTrue("setAgentAlertScope must fail closed if host settings never hydrate", failScope is M4CResult.Failure)
            assertTrue(
                "No update_settings RPC may be sent for agentScope without hydrated host settings",
                harness.bridge.sentRpcs.none { it.method == "update_settings" },
            )

            // Case 2: Host emits live settings frame with hidePreviews=true, quietHours=23:00-07:00, agentScope=owned_agents_only.
            harness.bridge.emitInboundFrame(
                "env-mac",
                sockId,
                JSONObject()
                    .put("type", "settings")
                    .put(
                        "settings",
                        JSONObject().put(
                            "notifications",
                            JSONObject()
                                .put("hidePreviews", true)
                                .put("agentScope", "owned_agents_only")
                                .put("phoneOnlyWhenAway", false)
                                .put("turnCompleteMode", "long_only")
                                .put("heldEscalationSecs", 60)
                                .put(
                                    "quietHours",
                                    JSONObject().put("enabled", true).put("start", "23:00").put("end", "07:00"),
                                ),
                        ),
                    )
                    .toString(),
            )
            harness.bridge.rpcResponder = { _ -> true to "{}" }
            harness.bridge.sentRpcs.clear()

            val awayRes = harness.settings.apply(SettingsMutation.Toggle(SettingsControlIds.NOTIFICATIONS_ONLY_AWAY, true))
            assertTrue("Toggling phoneOnlyWhenAway with hydrated settings must succeed", awayRes is M4CResult.Success)
            val sent = harness.bridge.sentRpcs.last { it.method == "update_settings" }
            val notif = JSONObject(sent.paramsJson).getJSONObject("notifications")
            assertTrue("hidePreviews=true must NOT be clobbered", notif.optBoolean("hidePreviews", false))
            assertEquals("owned_agents_only", notif.optString("agentScope"))
            assertEquals("23:00", notif.getJSONObject("quietHours").optString("start"))
            assertTrue(notif.getJSONObject("quietHours").optBoolean("enabled", false))
            assertTrue(notif.optBoolean("phoneOnlyWhenAway", false))

            // Also verify setAgentAlertScope + grace + finished + quiet preset preserve hidePreviews=true!
            val graceRes = harness.settings.apply(SettingsMutation.Choose(SettingsControlIds.NOTIFICATIONS_GRACE, 1))
            assertTrue("Changing desktop grace must succeed with hydrated settings", graceRes is M4CResult.Success)
            val sentGrace = JSONObject(harness.bridge.sentRpcs.last { it.method == "update_settings" }.paramsJson).getJSONObject("notifications")
            assertTrue("hidePreviews=true must survive desktopGrace write", sentGrace.optBoolean("hidePreviews", false))
            assertEquals(15, sentGrace.optInt("heldEscalationSecs"))

            val scopeRes = harness.settings.setAgentAlertScope(SettingsAgentAlertScope.ALL_AGENTS)
            assertTrue("setAgentAlertScope must succeed with hydrated settings", scopeRes is M4CResult.Success)
            val sentScope = JSONObject(harness.bridge.sentRpcs.last { it.method == "update_settings" }.paramsJson).getJSONObject("notifications")
            assertTrue("hidePreviews=true must survive agentScope write", sentScope.optBoolean("hidePreviews", false))
            assertEquals("all_agents", sentScope.optString("agentScope"))
        } finally {
            harness.runtime.scope.cancel()
        }
    }

    // ---- S1-P1-14: Desktop-managed SERVER_* reject cleanly (no snap-back) & local device prefs persist ----

    @Test
    fun s1p114_desktopManagedServerControlsRejectAndLocalDevicePrefsPersistAcrossRestart() = runTest {
        val savedByThePhone = LinkedHashMap<String, String>()
        val harness1 = createHostConnectorHarness(savedByThePhone)
        try {
            harness1.connectDirectHost("env-mac", "Mac Studio")

            val submodulesRes = harness1.settings.apply(
                SettingsMutation.Choose(SettingsControlIds.SERVER_SUBMODULES, ServerWorktreeSubmodules.RECURSIVE.ordinal),
            )
            assertTrue("SERVER_SUBMODULES must fail closed as desktop-managed", submodulesRes is M4CResult.Failure)
            assertTrue((submodulesRes as M4CResult.Failure).error is M4CServiceError.ValidationFailed)

            for (chooseId in listOf(
                SettingsControlIds.SERVER_WORKSPACE,
                SettingsControlIds.SERVER_PERMISSIONS,
                SettingsControlIds.SERVER_STREAMING,
            )) {
                val res = harness1.settings.apply(SettingsMutation.Choose(chooseId, 1))
                assertTrue("$chooseId must fail closed as desktop-managed", res is M4CResult.Failure)
            }
            for (toggleId in listOf(
                SettingsControlIds.SERVER_PULL,
                SettingsControlIds.SERVER_CREDITS,
                SettingsControlIds.SERVER_USAGE,
            )) {
                val res = harness1.settings.apply(SettingsMutation.Toggle(toggleId, true))
                assertTrue("$toggleId must fail closed as desktop-managed", res is M4CResult.Failure)
            }

            assertTrue(harness1.settings.apply(SettingsMutation.Step(SettingsControlIds.APPEARANCE_TEXT_SIZE, 20)) is M4CResult.Success)
            assertTrue(harness1.settings.apply(SettingsMutation.Toggle(SettingsControlIds.THREAD_USE_LAST_PROJECT, false)) is M4CResult.Success)
            assertTrue(harness1.settings.apply(SettingsMutation.Choose(SettingsControlIds.FOLLOW_UP_BEHAVIOR, 0)) is M4CResult.Success)
            assertTrue(
                harness1.settings.apply(
                    SettingsMutation.Choose(PR_ROUTING_CONTROL_PREFIX + "env-mac", SettingsPullRequestRouting.READ_WRITE.ordinal),
                ) is M4CResult.Success,
            )
        } finally {
            harness1.runtime.scope.cancel()
        }

        val harness2 = createHostConnectorHarness(savedByThePhone)
        try {
            harness2.connectDirectHost("env-mac", "Mac Studio")
            val snap = (harness2.settings.loadSnapshot() as M4CResult.Success).value
            assertEquals("Text size must persist across restart", 20, snap.appearance.textSizePt)
            assertFalse("useLastProject must persist across restart", snap.threadBehavior.useLastProject)
            assertEquals(
                "PR routing preference must persist across restart",
                SettingsPullRequestRouting.READ_WRITE,
                snap.machines.first { it.id == "env-mac" }.pullRequestRouting,
            )
        } finally {
            harness2.runtime.scope.cancel()
        }
    }

    // ---- S1-P1-15: Memory V2 revert/save/config/undo races & zero relayed LocalUiOnly ----

    @Test
    fun s1p115_memoryV2RevertSaveConfigUndoRacesFixed() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        Dispatchers.setMain(dispatcher)

        val revertGate = CompletableDeferred<M4CResult<SettingsSuiteSnapshot>>()
        val saveGate = CompletableDeferred<M4CResult<Pair<SettingsSuiteSnapshot, SettingsMemoryV2FileDraft>>>()
        val configGate1 = CompletableDeferred<M4CResult<SettingsSuiteSnapshot>>()
        val configGate2 = CompletableDeferred<M4CResult<SettingsSuiteSnapshot>>()
        val undoGate = CompletableDeferred<M4CResult<Pair<SettingsSuiteSnapshot, MemoryUndoResult>>>()
        var historyLoads = 0
        var configCalls = 0

        val baseEnv = SettingsEnvironment("env-mac", "Mac Studio", SettingsEnvironmentKind.GOAT2, connected = true, penTarget = "env-mac")
        val baseSnapshot = SettingsSuiteSnapshot(
            account = testAccount(),
            environments = listOf(baseEnv),
            memory = listOf(SettingsMemoryItem("USER.md", "hello", "machine", false, "env-mac", "USER.md", false, "env-mac")),
            memoryConfigByEnvironment = mapOf("env-mac" to SettingsMemoryV2Config(memoryEnabled = true, dreamEnabled = false, dreamRequireL1Approval = false)),
        )

        val fakeService = object : SettingsSuiteService {
            override suspend fun loadSnapshot() = M4CResult.Success(baseSnapshot)
            override suspend fun apply(mutation: SettingsMutation) = M4CResult.Success(baseSnapshot)
            override suspend fun deleteAccount(email: String, phrase: String) = M4CResult.Success(baseSnapshot)
            override suspend fun readMemoryFile(environmentId: String, path: String) = M4CResult.Success(
                SettingsMemoryV2FileDraft(environmentId, path, "v1", "v1", baseRevision = "rev-1"),
            )
            override suspend fun writeMemoryFile(environmentId: String, path: String, content: String, baseRevision: String?) = saveGate.await()
            override suspend fun loadMemoryHistoryRuns(environmentId: String, filter: SettingsMemoryV2HistoryFilter): M4CResult<List<SettingsMemoryV2HistoryRun>> {
                historyLoads += 1
                return M4CResult.Success(emptyList())
            }
            override suspend fun revertMemoryHistoryRun(environmentId: String, runId: String) = revertGate.await()
            override suspend fun updateMemoryConfig(environmentId: String, patch: SettingsMemoryV2ConfigPatch): M4CResult<SettingsSuiteSnapshot> {
                configCalls += 1
                return if (configCalls == 1) configGate1.await() else configGate2.await()
            }
            override suspend fun removeMemoryWithUndo(environmentId: String, memoryId: String) = M4CResult.Success(
                baseSnapshot.copy(memory = emptyList()) to MemoryRemovedBackup(memoryId, environmentId, memoryId, "hello", "env-mac", "Mac Studio"),
            )
            override suspend fun undoRemoveMemory(environmentId: String, path: String, content: String) = undoGate.await()
        }

        val vm = SettingsSuiteViewModel(service = fakeService)
        vm.load()
        advanceUntilIdle()

        // 15A: revertMemoryHistoryRun must NOT fire loadMemoryHistoryRuns before revert completes!
        vm.revertMemoryHistoryRun("env-mac", "run-1")
        testScheduler.runCurrent()
        assertEquals("History must NOT reload before revert RPC completes", 0, historyLoads)
        revertGate.complete(M4CResult.Success(baseSnapshot))
        advanceUntilIdle()
        assertEquals("History must reload exactly once AFTER revert succeeds", 1, historyLoads)

        // 15B: saveMemoryV2Draft must preserve concurrent typing entered while save is in flight!
        vm.openMemoryV2Editor("env-mac", "USER.md")
        advanceUntilIdle()
        vm.updateMemoryV2DraftContent("v1 + saved edit")
        vm.saveMemoryV2Draft()
        testScheduler.runCurrent()
        vm.updateMemoryV2DraftContent("v1 + saved edit + extra typing")
        saveGate.complete(
            M4CResult.Success(
                baseSnapshot to SettingsMemoryV2FileDraft("env-mac", "USER.md", "v1 + saved edit", "v1 + saved edit", baseRevision = "rev-2"),
            ),
        )
        advanceUntilIdle()
        val editorAfterSave = vm.uiState.value.memoryV2Editor
        assertNotNull(editorAfterSave)
        assertEquals("In-flight typing must NOT be overwritten by stale save response", "v1 + saved edit + extra typing", editorAfterSave!!.content)
        assertEquals("rev-2", editorAfterSave.baseRevision)
        assertTrue("Draft must remain dirty when user typed during save", editorAfterSave.dirty)

        // 15C: Concurrent updateMemoryV2Config toggles must NOT snap back Toggle B when Toggle A finishes!
        vm.updateMemoryV2Config("env-mac", SettingsMemoryV2ConfigPatch(dreamEnabled = true))
        vm.updateMemoryV2Config("env-mac", SettingsMemoryV2ConfigPatch(dreamRequireL1Approval = true))
        testScheduler.runCurrent()
        assertTrue(vm.uiState.value.effectiveMemoryV2Config("env-mac").dreamEnabled)
        assertTrue(vm.uiState.value.effectiveMemoryV2Config("env-mac").dreamRequireL1Approval)
        val snapAfterFirst = baseSnapshot.copy(
            memoryConfigByEnvironment = mapOf("env-mac" to SettingsMemoryV2Config(memoryEnabled = true, dreamEnabled = true, dreamRequireL1Approval = false)),
        )
        configGate1.complete(M4CResult.Success(snapAfterFirst))
        testScheduler.runCurrent()
        assertTrue(
            "Second in-flight toggle must NOT snap back when first config write finishes",
            vm.uiState.value.effectiveMemoryV2Config("env-mac").dreamRequireL1Approval,
        )
        val snapAfterSecond = baseSnapshot.copy(
            memoryConfigByEnvironment = mapOf("env-mac" to SettingsMemoryV2Config(memoryEnabled = true, dreamEnabled = true, dreamRequireL1Approval = true)),
        )
        configGate2.complete(M4CResult.Success(snapAfterSecond))
        advanceUntilIdle()
        assertTrue(vm.uiState.value.effectiveMemoryV2Config("env-mac").dreamRequireL1Approval)

        // 15D: undoMemoryRemove must NOT clobber concurrent SettingsSuiteUiState edits (e.g. search query)!
        vm.request(SettingsConfirmation.ForgetMemory("USER.md"))
        vm.confirm(SettingsConfirmation.ForgetMemory("USER.md"))
        advanceUntilIdle()
        vm.undoMemoryRemove()
        testScheduler.runCurrent()
        vm.setQuery("concurrent-search")
        undoGate.complete(M4CResult.Success(baseSnapshot to MemoryUndoResult.RESTORED))
        advanceUntilIdle()
        assertEquals("Concurrent query update must NOT be clobbered by memory undo completion", "concurrent-search", vm.uiState.value.query)
        assertEquals("activeMutations must return cleanly to 0", 0, vm.uiState.value.activeMutations)
    }

    @Test
    fun s1p115_relayedMemoryRpcsFailClosedWithoutAttachingMachine() = runTest {
        val harness = createHostConnectorHarness()
        try {
            val hubSock = harness.connectDirectHost("env-hub", "Hub Studio")
            harness.bridge.emitInboundFrame(
                "env-hub",
                hubSock,
                JSONObject()
                    .put("type", "fleet")
                    .put(
                        "machines",
                        JSONArray().put(
                            JSONObject()
                                .put("nodeId", "peer-mini")
                                .put("name", "Remote Mini")
                                .put("status", "online")
                                .put("isLocalHub", false),
                        ),
                    )
                    .toString(),
            )
            harness.bridge.sentRpcs.clear()

            val removeRes = harness.settings.removeMemoryWithUndo("peer-mini", "MEMORY.md")
            assertTrue("Relayed removeMemoryWithUndo must fail closed without sending LocalUiOnly RPC", removeRes is M4CResult.Failure)

            val undoRes = harness.settings.undoRemoveMemory("peer-mini", "MEMORY.md", "body")
            assertTrue("Relayed undoRemoveMemory must fail closed without sending LocalUiOnly RPC", undoRes is M4CResult.Failure)

            assertTrue(
                "ZERO memory_* RPCs may be sent with relayed machine targeting",
                harness.bridge.sentRpcs.none { it.method.startsWith("memory_") },
            )
        } finally {
            harness.runtime.scope.cancel()
        }
    }

    // ---- S1-P1-16: No premature resetSession/resetBotMemory banners ----

    @Test
    fun s1p116_botResetBannersDoNotFirePrematurelyBeforeConfirmationAndSuccess() {
        val dispatcher = kotlinx.coroutines.test.UnconfinedTestDispatcher()
        Dispatchers.setMain(dispatcher)
        val resetGate = CompletableDeferred<M4CResult<SettingsSuiteSnapshot>>()
        val env = SettingsEnvironment(
            id = "env-mac",
            label = "Mac Studio",
            kind = SettingsEnvironmentKind.GOAT2,
            supportsHome = true,
            connected = true,
            penTarget = "env-mac",
        )
        val snap = SettingsSuiteSnapshot(
            account = testAccount(),
            environments = listOf(env),
            goatBot = SettingsGoatBotPrefs(
                homeComputer = "Mac Studio",
                homeEnvironmentId = "env-mac",
                mainBotId = "goat",
                mainBotName = "GOAT Bot",
                canEditProfile = true,
            ),
        )
        val service = object : SettingsSuiteService {
            override suspend fun loadSnapshot() = M4CResult.Success(snap)
            override suspend fun apply(mutation: SettingsMutation) = resetGate.await()
            override suspend fun deleteAccount(email: String, phrase: String) = M4CResult.Success(snap)
        }
        val vm = SettingsSuiteViewModel(service = service)
        vm.load()

        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup().get()
        activity.setContent {
            GoatNativeTheme {
                Box(Modifier.fillMaxWidth().height(1800.dp)) {
                    SettingsGoatBotScreen(snapshot = snap, state = vm.uiState.value, viewModel = vm)
                }
            }
        }
        idleUi()

        clickNodeWithText(activity, "Reset bot memory")
        idleUi()
        val textsAfterMemoryTap = collectSemanticsTexts(activity)
        assertFalse(
            "Tapping Reset bot memory must NOT display 'Bot memory reset.' before user confirms and RPC succeeds",
            textsAfterMemoryTap.any { it.contains("Bot memory reset", ignoreCase = true) },
        )

        clickNodeWithText(activity, "Reset session")
        idleUi()
        val textsWhileSessionResetInFlight = collectSemanticsTexts(activity)
        assertFalse(
            "Tapping Reset session must NOT display 'Session reset.' while RPC is still in flight or failed",
            textsWhileSessionResetInFlight.any { it.contains("Session reset", ignoreCase = true) },
        )

        resetGate.complete(M4CResult.Failure(M4CServiceError.Offline("Host offline")))
        idleUi()
        assertNull("Failed reset session must NOT set statusBannerMessage", vm.uiState.value.statusBannerMessage)
    }

    @Test
    fun s1p116_botResetSuccessSetsConfirmedBannerAndUpdateBotProfileSendsStandingInstructions() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        Dispatchers.setMain(dispatcher)
        val env = SettingsEnvironment(
            id = "env-mac",
            label = "Mac Studio",
            kind = SettingsEnvironmentKind.GOAT2,
            supportsHome = true,
            connected = true,
            penTarget = "env-mac",
        )
        val snap = SettingsSuiteSnapshot(account = testAccount(), environments = listOf(env))
        val okService = object : SettingsSuiteService {
            override suspend fun loadSnapshot() = M4CResult.Success(snap)
            override suspend fun apply(mutation: SettingsMutation) = M4CResult.Success(snap)
            override suspend fun deleteAccount(email: String, phrase: String) = M4CResult.Success(snap)
        }
        val vm = SettingsSuiteViewModel(service = okService)
        vm.load()
        advanceUntilIdle()

        // Confirming ResetBotMemory sets confirmed banner ONLY after M4CResult.Success.
        vm.request(SettingsConfirmation.ResetBotMemory("goat", "GOAT Bot"))
        assertNull("Requesting confirmation alone must NOT set statusBannerMessage", vm.uiState.value.statusBannerMessage)
        vm.confirm(SettingsConfirmation.ResetBotMemory("goat", "GOAT Bot"))
        advanceUntilIdle()
        assertEquals(
            "Bot memory reset. Active sessions will start fresh without prior memory.",
            vm.uiState.value.statusBannerMessage,
        )

        // UpdateBotProfile sends standing instructions on update_bot RPC (capped to 16,384 chars) and hydrates snapshot.
        val harness = createHostConnectorHarness()
        try {
            harness.connectDirectHost("env-mac", "Mac Studio")
            harness.bridge.rpcResponder = { _ -> true to "{}" }
            harness.bridge.sentRpcs.clear()

            val longInstructions = "Always cite path:line. " + "x".repeat(17_000)
            val res = harness.settings.apply(
                SettingsMutation.UpdateBotProfile("GOAT Bot", "Lead orchestrator", longInstructions),
            )
            assertTrue("UpdateBotProfile with instructions must succeed", res is M4CResult.Success)
            val updateRpc = harness.bridge.sentRpcs.last { it.method == "update_bot" }
            val params = JSONObject(updateRpc.paramsJson)
            assertEquals("GOAT Bot", params.optString("name"))
            assertEquals("Lead orchestrator", params.optString("purpose"))
            val sentInstructions = params.optString("instructions")
            assertEquals(LiveSettingsSuiteService.MAX_BOT_INSTRUCTIONS_CHARS, sentInstructions.length)
            assertTrue(sentInstructions.startsWith("Always cite path:line."))
            val updatedSnap = (res as M4CResult.Success).value
            assertEquals(sentInstructions, updatedSnap.goatBot.mainBotInstructions)
        } finally {
            harness.runtime.scope.cancel()
        }
    }

    @Test
    fun s2p113_refreshArchivedThreadsTracksIsRefreshingAndUpdatesSnapshot() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        Dispatchers.setMain(dispatcher)
        val refreshGate = CompletableDeferred<M4CResult<SettingsSuiteSnapshot>>()
        val initialSnap = SettingsSuiteSnapshot(account = testAccount(), archived = emptyList())
        val refreshedSnap = SettingsSuiteSnapshot(
            account = testAccount(),
            archived = listOf(SettingsArchivedThread("t-99", "Fresh archived", "Mac Studio", 2_000L, "env-mac", "goat")),
        )
        val service = object : SettingsSuiteService {
            override suspend fun loadSnapshot() = M4CResult.Success(initialSnap)
            override suspend fun apply(mutation: SettingsMutation) = refreshGate.await()
            override suspend fun deleteAccount(email: String, phrase: String) = M4CResult.Success(initialSnap)
        }
        val vm = SettingsSuiteViewModel(service = service)
        vm.load()
        advanceUntilIdle()
        assertFalse(vm.uiState.value.isRefreshing)

        vm.refreshArchivedThreads()
        testScheduler.runCurrent()
        assertTrue("isRefreshing must be true while Archive PTR is in flight", vm.uiState.value.isRefreshing)

        refreshGate.complete(M4CResult.Success(refreshedSnap))
        advanceUntilIdle()
        assertFalse("isRefreshing must return to false after Archive PTR completes", vm.uiState.value.isRefreshing)
        val loaded = (vm.uiState.value.loadState as si.goat.mobile.features.settings.SettingsSuiteLoadState.Loaded).snapshot
        assertEquals(1, loaded.archived.size)
        assertEquals("t-99", loaded.archived.first().id)

        // C-Gate P1 regression: bumping loadGeneration mid-PTR (e.g. concurrent load/mutation) must NOT stick isRefreshing=true!
        val stuckGate = CompletableDeferred<M4CResult<SettingsSuiteSnapshot>>()
        val vm2 = SettingsSuiteViewModel(service = object : SettingsSuiteService {
            override suspend fun loadSnapshot() = M4CResult.Success(refreshedSnap)
            override suspend fun apply(mutation: SettingsMutation) =
                if (mutation is SettingsMutation.Act && mutation.id == SettingsControlIds.ARCHIVED_REFRESH) stuckGate.await()
                else M4CResult.Success(refreshedSnap)
            override suspend fun deleteAccount(email: String, phrase: String) = M4CResult.Success(refreshedSnap)
        })
        vm2.load()
        advanceUntilIdle()
        vm2.refreshArchivedThreads()
        testScheduler.runCurrent()
        assertTrue(vm2.uiState.value.isRefreshing)
        // Concurrent load bumps loadGeneration while Archive PTR is still in flight.
        vm2.load(preserveStatus = true)
        testScheduler.runCurrent()
        stuckGate.complete(M4CResult.Success(initialSnap))
        advanceUntilIdle()
        assertFalse("isRefreshing must clear even when loadGeneration bumped during Archive PTR", vm2.uiState.value.isRefreshing)
        val kept = (vm2.uiState.value.loadState as si.goat.mobile.features.settings.SettingsSuiteLoadState.Loaded).snapshot
        assertEquals("Stale PTR result must still be ignored after newer load", 1, kept.archived.size)
    }

    @Test
    fun cgate_reEnableWithSyncDialFailureStillSyncsEnabledStateAndBeta16ForwardsCachedSkills() = runTest {
        // C-Gate P2 #2: Re-enabling a host when synchronous dial throws must still report enabled=true (no split-brain).
        val harness = createHostConnectorHarness()
        try {
            harness.pairing.upsertCloudAdmittedHost(
                environmentId = "env-offline",
                nodeId = "node-offline",
                label = "Offline Mac",
                remoteNoisePubB64 = "pk-offline",
                deviceId = "dev-off",
                relays = listOf("https://relay.goat.si"),
                direct = emptyList(),
            )
            harness.runtime.activeEnvironmentId = "env-offline"
            harness.runtime.rebuildHostList()
            assertTrue(harness.settings.setEnvironmentEnabled("env-offline", false) is M4CResult.Success)
            assertFalse(harness.pairing.getHost("env-offline")!!.isEnabled)

            // Force synchronous dial failure during re-enable.
            harness.bridge.openManagedSocketError = IllegalStateException("offline transport")
            val reEnableRes = harness.settings.setEnvironmentEnabled("env-offline", true)
            assertTrue("Re-enable must succeed when disk persistence succeeded even if sync dial fails", reEnableRes is M4CResult.Success)
            val detail = (reEnableRes as M4CResult.Success).value
            assertTrue("Detail must reflect persisted enabled=true", detail.enabled)
            assertFalse("Detail must honestly show connected=false when dial failed", detail.connected)
        } finally {
            harness.runtime.scope.cancel()
        }

        // C-Gate P2 #1: SettingsBeta16Controller.loadServerControls(includeSkills=true) uses cachedGlobalAndBuiltInSkills through cutover wrapper.
        val cachedSnap = si.goat.mobile.features.settings.pages.SettingsSkillsSnapshot(
            environmentId = "env-1",
            globalSkillsDir = "/home/user/.goat/skills",
            skills = listOf(si.goat.mobile.features.settings.pages.SettingsSkillRecord("goat-docs", "GOAT Docs", scope = "builtin", enabled = true)),
        )
        val wrappedService = object : SettingsSuiteService, SettingsBeta16Service {
            override suspend fun loadSnapshot() = M4CResult.Success(SettingsSuiteSnapshot(account = testAccount()))
            override suspend fun apply(mutation: SettingsMutation) = M4CResult.Success(SettingsSuiteSnapshot(account = testAccount()))
            override suspend fun deleteAccount(email: String, phrase: String) = M4CResult.Success(SettingsSuiteSnapshot(account = testAccount()))
            override suspend fun loadServerControls(environmentId: String) =
                M4CResult.Success(si.goat.mobile.features.settings.SettingsServerControls())
            override suspend fun loadComputerUseReadiness(environmentId: String) =
                M4CResult.Success(si.goat.mobile.features.settings.pages.ServerControlsComputerUseReadiness("Ready"))
            override fun cachedGlobalAndBuiltInSkills(environmentId: String) = cachedSnap
        }
        val controller = SettingsBeta16Controller(wrappedService, this)
        controller.loadServerControls("env-1", includeSkills = true)
        advanceUntilIdle()
        assertTrue("skillsLoaded must become true via SettingsBeta16Service.cachedGlobalAndBuiltInSkills without LiveSettingsSuiteService cast", controller.state.value.skillsLoaded)
        assertEquals(1, controller.state.value.allSkills.size)
        assertEquals("/home/user/.goat/skills", controller.state.value.globalSkillsDir)
    }

    // ---- S2-P1-13 + S2-P2-6: SettingsArchiveScreen Korean strings & Pull-to-Refresh ----

    @Test
    @Config(qualifiers = "ko")
    fun s2p113_and_s2p26_archiveScreenUsesKoreanStringsAndHasPullToRefresh() {
        Dispatchers.setMain(kotlinx.coroutines.test.UnconfinedTestDispatcher())
        val env = SettingsEnvironment("env-mac", "Mac Studio", SettingsEnvironmentKind.GOAT2, connected = true)
        val snap = SettingsSuiteSnapshot(
            account = testAccount(),
            environments = listOf(env),
            archived = listOf(
                SettingsArchivedThread("t-1", "Refactor settings", "Mac Studio", 1_000L, "env-mac", "goat"),
            ),
        )
        val vm = SettingsSuiteViewModel(service = object : SettingsSuiteService {
            override suspend fun loadSnapshot() = M4CResult.Success(snap)
            override suspend fun apply(mutation: SettingsMutation) = M4CResult.Success(snap)
            override suspend fun deleteAccount(email: String, phrase: String) = M4CResult.Success(snap)
        })
        vm.load()

        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup().get()
        activity.setContent {
            GoatNativeTheme {
                Box(Modifier.fillMaxWidth().height(900.dp)) {
                    SettingsArchiveScreen(snapshot = snap, state = vm.uiState.value, viewModel = vm)
                }
            }
        }
        idleUi()

        clickNodeWithContentDescription(activity, "보관된 스레드 옵션")
        // Bounded task pump: Compose DropdownMenu PopupLayout triggers a known Robolectric
        // zero-delay updateViewLayout/onGlobalLayout re-post loop under unbounded idle().
        val mainLooper = shadowOf(Looper.getMainLooper())
        repeat(40) { mainLooper.runOneTask() }
        val texts = collectSemanticsTexts(activity)
        assertFalse("Must NOT hardcode English 'Sort by archived date' in KO", texts.any { it == "Sort by archived date" })
        assertFalse("Must NOT hardcode English 'Refresh archived threads' in KO", texts.any { it == "Refresh archived threads" })
        assertTrue("Must render Korean sort header", texts.any { it.contains("보관") && it.contains("정렬") })
        assertTrue("Must render Korean refresh item", texts.any { it.contains("새로고침") })
        assertEquals("보관된 날짜순 정렬", activity.getString(R.string.settings_archive_sort_by_date))
        assertEquals("보관된 스레드 새로고침", activity.getString(R.string.settings_archive_refresh))
    }

    // ---- S2-P1-14: SettingsMachinesScreen Korean localization ----

    @Test
    @Config(qualifiers = "ko")
    fun s2p114_machinesScreenRendersKoreanForHubRecoveryAndPrRouting() {
        Dispatchers.setMain(kotlinx.coroutines.test.UnconfinedTestDispatcher())
        val snap = SettingsSuiteSnapshot(
            account = testAccount(),
            machines = listOf(
                SettingsMachine("env-hub", "Mac Studio", isHub = true, online = false, connectionState = "error"),
                SettingsMachine("env-standby", "Mac mini", isHub = false, online = true, connectionState = "connected"),
            ),
        )
        val vm = SettingsSuiteViewModel(service = object : SettingsSuiteService {
            override suspend fun loadSnapshot() = M4CResult.Success(snap)
            override suspend fun apply(mutation: SettingsMutation) = M4CResult.Success(snap)
            override suspend fun deleteAccount(email: String, phrase: String) = M4CResult.Success(snap)
        })
        vm.load()

        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup().get()
        activity.setContent {
            GoatNativeTheme {
                Box(Modifier.fillMaxWidth().height(1600.dp)) {
                    SettingsMachinesScreen(
                        viewModel = vm,
                        actions = SettingsActions(
                            back = {},
                            open = {},
                            canOpen = { it is SettingsTarget.EnvironmentDetail || it is SettingsTarget.PairMachine },
                        ),
                    )
                }
            }
        }
        idleUi()

        val texts = collectSemanticsTexts(activity)
        assertFalse("Must NOT leak English 'Use Mac mini' in KO", texts.any { it == "Use Mac mini" })
        assertFalse("Must NOT leak English 'Set Mac mini as main computer' in KO", texts.any { it == "Set Mac mini as main computer" })
        assertFalse("Must NOT leak English 'Main computer (Mac Studio) is offline' in KO", texts.any { it == "Main computer (Mac Studio) is offline" })
        assertFalse("Must NOT leak English 'Fleet 1/2 online' in KO", texts.any { it == "Fleet 1/2 online" })
        assertTrue("Must show the Korean recovery action", texts.any { it.contains("메인 기기로 설정") })
        assertTrue("Must show Korean Use standby action", texts.any { it.contains("Mac mini 사용") })
    }

    // ---- Helpers ----

    private data class ConnectorHarness(
        val bridge: FakeNativeClientBridge,
        val runtime: LiveGoatCoreClientRuntime,
        val pairing: LiveGoatCoreClientPairing,
        val connector: LiveGoatCoreClientHostConnector,
        val settings: LiveSettingsSuiteService,
    ) {
        fun connectDirectHost(envId: String, label: String): String {
            pairing.upsertCloudAdmittedHost(
                environmentId = envId,
                nodeId = "node-$envId",
                label = label,
                remoteNoisePubB64 = "pk-$envId",
                deviceId = "dev-$envId",
                relays = listOf("https://relay.goat.si"),
                direct = emptyList(),
            )
            runtime.activeEnvironmentId = envId
            runtime.rebuildHostList()
            connector.tryDial(pairing.getHost(envId)!!, explicitDemand = true)
            val sock = bridge.openedManagedSockets.last { it.first == envId }.second.socketId
            bridge.emitInboundFrame(envId, sock, """{"type":"phone_hello","environmentId":"$envId"}""")
            return sock
        }
    }

    private fun createHostConnectorHarness(secretMap: MutableMap<String, String> = LinkedHashMap()): ConnectorHarness {
        val bridge = FakeNativeClientBridge()
        val workspace = MutableStateFlow(
            WorkspaceSnapshot(
                CoreConnectionState.Disconnected, null, "Mac Studio", 0,
                emptyList(), emptyList(), emptyList(), emptyList(),
            ),
        )
        val secretStore = object : si.goat.mobile.core.storage.SecureSecretStore {
            override fun getString(key: String): String? = secretMap[key]
            override fun putString(key: String, value: String): Boolean { secretMap[key] = value; return true }
            override fun remove(key: String): Boolean = secretMap.remove(key) != null
            override fun contains(key: String): Boolean = secretMap.containsKey(key)
        }
        lateinit var pairing: LiveGoatCoreClientPairing
        val runtime = LiveGoatCoreClientRuntime(
            penChannel = PenChannel.DEV,
            onAlertFrame = null,
            bridge = bridge,
            workspaceFlow = workspace,
            pairingFlow = MutableStateFlow(PairingState.Ready),
            threadFlows = ConcurrentHashMap(),
            streamingDeltaFlows = ConcurrentHashMap(),
            hostLookup = { pairing.getHost(it) },
            allHostsProvider = { pairing.allHosts() },
            ioDispatcher = Dispatchers.Unconfined,
            clockMs = { 300_000L },
        )
        pairing = LiveGoatCoreClientPairing(
            bridge = bridge,
            penChannel = PenChannel.DEV,
            secretStore = secretStore,
            onPairingState = {},
            onHostPaired = {},
            onOpenManagedSocket = { host, identity ->
                LiveGoatCoreClientRuntimeSocketLifecycle.openSerially(runtime, host, identity)
            },
            ioDispatcher = Dispatchers.Unconfined,
            clockMs = { 300_000L },
        )
        val noOpPush = object : LivePushGateway {
            override suspend fun register(noiseKeyB64: String, baseUrl: String, accountId: String, deviceId: String, platform: String, pushToken: String, environment: String, entitlement: String) = true
            override suspend fun unregister(noiseKeyB64: String, baseUrl: String, accountId: String, deviceId: String, entitlement: String) = true
        }
        val connector = LiveGoatCoreClientHostConnector(
            bridge = bridge,
            runtime = runtime,
            workspaceFlow = workspace,
            pairingControllerProvider = { pairing },
            pushController = LiveFcmPushController(
                gateway = noOpPush,
                connectedEnvironments = { emptyList() },
                pushTargetForEnvironment = { null },
                noiseKeyForEnvironment = { null },
                deviceIdForEnvironment = { "dev-test" },
                entitlementProvider = { "development" },
                onStateChanged = {},
            ),
            botAvatarCache = LiveBotAvatarCache(),
            terminalsStore = LiveThreadsTerminalsStore(runtime),
            missingKeyText = { "Missing key for $it" },
            isVisible = { true },
            onPushStateSynced = {},
            clockMs = { 300_000L },
        )
        val settings = LiveSettingsSuiteService(
            runtime = runtime,
            reconnectHost = { connector.reconnectHostById(it) },
            removeHost = { connector.removeHost(it) },
            switchActiveHost = { connector.switchActiveHost(it) },
            updateHostConnection = { envId, label, url -> connector.updateHost(envId, label, url) },
            addHostDirectAddress = { envId, addr -> connector.addHostDirectAddress(envId, addr) },
            removeHostDirectAddress = { envId, addr -> connector.removeHostDirectAddress(envId, addr) },
            pairedHostLookup = { pairing.getHost(it) },
            contextProvider = { context },
        )
        pairing.earlierRouting = settings.earlierPullRequestRoutingImpl()
        runtime.pullRequestRouting = PullRequestRoutingPermissions(
            read = pairing::getPullRequestRouting,
            write = { id, routing -> pairing.setPullRequestRouting(id, routing); CoreActionResult.Accepted },
        )
        bridge.subscribeWake { _, _ -> runtime.scheduleDrain() }
        return ConnectorHarness(bridge, runtime, pairing, connector, settings)
    }

    private fun idleUi() {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(250))
    }

    private fun collectSemanticsNodes(activity: ComponentActivity): List<SemanticsNode> {
        val out = mutableListOf<SemanticsNode>()
        val seenRoots = HashSet<android.view.View>()
        fun walk(view: android.view.View) {
            if (view is ViewRootForTest) {
                out.addAll(view.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false))
            }
            if (view is android.view.ViewGroup) {
                for (i in 0 until view.childCount) walk(view.getChildAt(i))
            }
        }
        val roots = mutableListOf<android.view.View>(activity.window.decorView)
        runCatching {
            val wmgClass = Class.forName("android.view.WindowManagerGlobal")
            val instance = wmgClass.getMethod("getInstance").invoke(null)
            val viewsField = wmgClass.getDeclaredField("mViews").apply { isAccessible = true }
            @Suppress("UNCHECKED_CAST")
            val allViews = viewsField.get(instance) as? List<android.view.View>
            allViews?.forEach { roots.add(it) }
        }
        for (root in roots) {
            if (seenRoots.add(root)) walk(root)
        }
        return out
    }

    private fun collectSemanticsTexts(activity: ComponentActivity): List<String> =
        collectSemanticsNodes(activity).flatMap { node ->
            buildList {
                node.config.getOrNull(SemanticsProperties.Text)?.forEach { add(it.text) }
                node.config.getOrNull(SemanticsProperties.ContentDescription)?.forEach { add(it) }
            }
        }

    private fun clickNodeWithText(activity: ComponentActivity, needle: String) {
        val node = collectSemanticsNodes(activity).firstOrNull { n ->
            n.config.getOrNull(SemanticsProperties.Text)?.any { it.text.contains(needle, ignoreCase = true) } == true &&
                n.config.getOrNull(androidx.compose.ui.semantics.SemanticsActions.OnClick) != null
        } ?: collectSemanticsNodes(activity).firstOrNull { n ->
            n.config.getOrNull(SemanticsProperties.Text)?.any { it.text.contains(needle, ignoreCase = true) } == true
        }
        assertNotNull("Expected clickable node containing '$needle'", node)
        var target: SemanticsNode? = node
        while (target != null && target.config.getOrNull(androidx.compose.ui.semantics.SemanticsActions.OnClick) == null) {
            target = target.parent
        }
        assertNotNull("No OnClick action found for '$needle'", target)
        target!!.config[androidx.compose.ui.semantics.SemanticsActions.OnClick].action?.invoke()
    }

    private fun clickNodeWithContentDescription(activity: ComponentActivity, desc: String) {
        val node = collectSemanticsNodes(activity).firstOrNull { n ->
            n.config.getOrNull(SemanticsProperties.ContentDescription)?.any { it == desc } == true
        }
        assertNotNull("Expected node with contentDescription '$desc'", node)
        var target: SemanticsNode? = node
        while (target != null && target.config.getOrNull(androidx.compose.ui.semantics.SemanticsActions.OnClick) == null) {
            target = target.parent
        }
        assertNotNull("No OnClick action found for '$desc'", target)
        target!!.config[androidx.compose.ui.semantics.SemanticsActions.OnClick].action?.invoke()
    }
}
