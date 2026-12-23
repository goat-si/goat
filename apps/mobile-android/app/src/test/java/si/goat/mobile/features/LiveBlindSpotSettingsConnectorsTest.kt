package si.goat.mobile.features

import android.content.Intent
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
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
import org.robolectric.Shadows
import org.robolectric.annotation.Config
import si.goat.mobile.BuildConfig
import si.goat.mobile.FakeNativeClientBridge
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.features.settings.LiveSettingsSuiteService
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskModelSelection
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskRuntimeMode
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskReadOnlyTrigger
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskSchedule
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskUpsertRequest
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskWorkspaceStrategy
import si.goat.mobile.features.settings.notifications.SettingsAgentAlertScope
import si.goat.mobile.features.settings.SettingsConfirmation
import si.goat.mobile.features.settings.SettingsConnectorAccess
import si.goat.mobile.features.settings.SettingsConnectorStatus
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.SettingsDesktopGrace
import si.goat.mobile.features.settings.SettingsFinishedTurnAlerts
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.SettingsSuiteViewModelHolder
import si.goat.mobile.features.settings.scheduledtasks.SettingsTaskPatch
import si.goat.mobile.features.settings.scheduledtasks.WebhookSignatureConfig
import si.goat.mobile.features.settings.machines.WorktreeCleanupPatch
import java.io.File
import java.util.concurrent.ConcurrentHashMap

/**
 * Focused regression suite for Audit #1 P0-22, P0-21, and P0-20 in LiveSettingsSuiteService
 * and SettingsSuite Connectors/Routines/Notifications/Account flows.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class LiveBlindSpotSettingsConnectorsTest {

    private data class RecordedHttp(
        val method: String,
        val path: String,
        val body: String?,
    )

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
        envId: String = "env-uuid-1111-2222-3333-444444444444",
        penNodeId: String = "pennode26charbase32abcdefg",
        label: String = "Mac Studio",
        httpHandler: ((method: String, path: String, body: String?) -> Pair<Int, String>)? = null,
    ): Pair<LiveGoatCoreClient, String> {
        val appContext = RuntimeEnvironment.getApplication()
        val store = InMemorySecretStore()
        store.putString(
            LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
            JSONArray().put(
                JSONObject()
                    .put("environmentId", envId)
                    .put("label", label)
                    .put("nodeId", penNodeId)
                    .put("remoteNoisePubB64", ApprovalCodec.encode(ByteArray(32) { 0x22 }))
                    .put("deviceId", "phone-dev-bs-1")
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
            penHttpExecute = { req, bytes ->
                val method = req.optString("method", "GET")
                val path = req.optString("path", "")
                val bodyStr = bytes?.toString(Charsets.UTF_8)
                val (status, respBody) = httpHandler?.invoke(method, path, bodyStr) ?: (404 to "{}")
                val sinkPath = req.optString("sinkPath", "")
                if (sinkPath.isNotBlank()) {
                    File(sinkPath).writeText(respBody, Charsets.UTF_8)
                }
                JSONObject()
                    .put("status", status)
                    .put("body", respBody)
                    .put("bytesWritten", respBody.toByteArray(Charsets.UTF_8).size.toLong())
            },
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
                .put("label", label)
                .put("phoneId", "phone-local-bs-01")
                .put(
                    "hello",
                    JSONObject()
                        .put("protocolVersion", 2)
                        .put("hostVersion", "2.5.0")
                        .put("capabilities", JSONArray().put("host_memory").put("goat_bot_home")),
                )
                .put(
                    "scopes",
                    JSONArray()
                        .put("orchestration:read")
                        .put("orchestration:operate")
                        .put("settings:write")
                        .put("memory:read")
                        .put("memory:write"),
                )
                .toString(),
        )
        runCurrent()
        return client to socketId
    }

    private fun seedHostSettingsAndBots(
        bridge: FakeNativeClientBridge,
        envId: String,
        socketId: String,
        mainBotId: String = "atlas-main",
    ) {
        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject()
                .put("type", "settings")
                .put(
                    "settings",
                    JSONObject()
                        .put("promptSuggestions", true)
                        .put("goatBotAlerts", "needs_you")
                        .put(
                            "notifications",
                            JSONObject()
                                .put("agentScope", "owned_agents_only")
                                .put(
                                    "quietHours",
                                    JSONObject()
                                        .put("enabled", true)
                                        .put("start", "21:30")
                                        .put("end", "06:45")
                                        .put("timezone", "Asia/Seoul"),
                                )
                                .put("turnCompleteMode", "long_only")
                                .put("phoneOnlyWhenAway", false)
                                .put("awayAfterSecs", 180)
                                .put("heldEscalationSecs", 45)
                                .put("muteExemptNeedsYou", false),
                        )
                        .put(
                            "worktreeCleanup",
                            JSONObject()
                                .put("worktreeKeepRecent", 8)
                                .put("worktreeAfterDays", 30)
                                .put("worktreeOnArchive", false)
                                .put("worktreeSnapshotChanges", true)
                                .put("worktreeSnapshotDays", 60)
                                .put("worktreeCleanupPreview", true),
                        ),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject()
                .put("type", "cards_reset")
                .put("subId", "sub-cards-1")
                .toString(),
        )
        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject()
                .put("type", "bot_changed")
                .put("subId", "sub-cards-1")
                .put(
                    "bot",
                    JSONObject()
                        .put("botId", mainBotId)
                        .put("role", "main")
                        .put("name", "Atlas")
                        .put("purpose", "Main orchestrator")
                        .put("sessionThreadId", "thr-$mainBotId-main")
                        .put("defaultModelSelection", JSONObject().put("instanceId", "claude").put("model", "claude-opus-4")),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject()
                .put("type", "cards_caught_up")
                .put("subId", "sub-cards-1")
                .toString(),
        )
    }

    @Test
    fun p0_22_notificationsClonePreservesAllFieldsAndDynamicBotIdNeverHardcodesGoatBot() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { _ -> true to "{}" }
        val envId = "env-uuid-1111-2222-3333-444444444444"
        val (client, socketId) = attachLiveClient(bridge, dispatcher, envId = envId)
        seedHostSettingsAndBots(bridge, envId, socketId, mainBotId = "atlas-main")
        val service = client.settingsSuite
        service.loadSnapshot()
        bridge.sentRpcs.clear()

        // Toggle only quiet hours -> every sibling field + timezone must survive intact
        val res = service.apply(SettingsMutation.Toggle(SettingsControlIds.NOTIFICATIONS_QUIET, false))
        assertTrue(res is M4CResult.Success)
        val notif = JSONObject(bridge.sentRpcs.last { it.method == "update_settings" }.paramsJson)
            .getJSONObject("notifications")
        assertFalse(notif.getJSONObject("quietHours").getBoolean("enabled"))
        assertEquals("21:30", notif.getJSONObject("quietHours").getString("start"))
        assertEquals("06:45", notif.getJSONObject("quietHours").getString("end"))
        assertEquals("Asia/Seoul", notif.getJSONObject("quietHours").getString("timezone"))
        assertEquals("owned_agents_only", notif.getString("agentScope"))
        assertEquals("long_only", notif.getString("turnCompleteMode"))
        assertFalse(notif.getBoolean("phoneOnlyWhenAway"))
        assertEquals(180, notif.getInt("awayAfterSecs"))
        assertEquals(45, notif.getInt("heldEscalationSecs"))
        assertFalse(notif.getBoolean("muteExemptNeedsYou"))

        // Subsequent toggle/choice/scope writes preserve prior changes
        service.apply(SettingsMutation.Choose(SettingsControlIds.NOTIFICATIONS_FINISHED, SettingsFinishedTurnAlerts.ALWAYS.ordinal))
        service.apply(SettingsMutation.Choose(SettingsControlIds.NOTIFICATIONS_GRACE, SettingsDesktopGrace.SECONDS_15.ordinal))
        service.setAgentAlertScope(SettingsAgentAlertScope.ALL_AGENTS)
        val finalNotif = JSONObject(bridge.sentRpcs.last { it.method == "update_settings" }.paramsJson)
            .getJSONObject("notifications")
        assertEquals("all_agents", finalNotif.getString("agentScope"))
        assertEquals("always", finalNotif.getString("turnCompleteMode"))
        assertEquals(15, finalNotif.getInt("heldEscalationSecs"))
        assertEquals(180, finalNotif.getInt("awayAfterSecs"))
        assertFalse(finalNotif.getBoolean("phoneOnlyWhenAway"))

        // Dynamic main botId resolves from botRoster ("atlas-main", NEVER "goat-bot")
        service.apply(SettingsMutation.UpdateBotProfile("Atlas Prime", "Chief orchestrator"))
        val botRpc = bridge.sentRpcs.last { it.method == "update_bot" }
        assertEquals("atlas-main", JSONObject(botRpc.paramsJson).getString("botId"))

        // P0-22 / C-Gate P1: local paired host must NEVER send LocalUiOnly local list_bots {}
        assertFalse(
            "Local paired host must NEVER send LocalUiOnly list_bots without machine",
            bridge.sentRpcs.any { it.method == "list_bots" && !JSONObject(it.paramsJson).has("machine") },
        )
    }

    @Test
    fun p0_22_upsertScheduledTaskOmitsProjectIdBoundThreadIdAndWebhookScheduleOnUpdateAndListsAppEventReadOnly() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val envId = "env-uuid-1111-2222-3333-444444444444"
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "list_scheduled_tasks" -> true to JSONObject().put(
                    "scheduledTasks",
                    JSONArray()
                        .put(
                            JSONObject()
                                .put("scheduledTaskId", "st-interval")
                                .put("title", "CI check")
                                .put("prompt", "Check CI")
                                .put("enabled", true)
                                .put("schedule", JSONObject().put("type", "interval").put("everyMs", 600_000L)),
                        )
                        .put(
                            JSONObject()
                                .put("scheduledTaskId", "st-app-event")
                                .put("title", "GitHub Push Trigger")
                                .put("prompt", "React to push")
                                .put("enabled", true)
                                .put(
                                    "schedule",
                                    JSONObject()
                                        .put("type", "app_event")
                                        .put("provider", "github")
                                        .put("connectionId", "gh-1")
                                        .put("eventType", "push"),
                                ),
                        ),
                ).toString()
                "update_scheduled_task" -> true to JSONObject().put(
                    "scheduledTask",
                    JSONObject()
                        .put("scheduledTaskId", "st-wh-1")
                        .put("title", "Webhook updated")
                        .put("prompt", "Triage")
                        .put("enabled", true)
                        .put("schedule", JSONObject().put("type", "webhook")),
                ).toString()
                else -> true to "{}"
            }
        }
        val (client, socketId) = attachLiveClient(bridge, dispatcher, envId = envId)
        seedHostSettingsAndBots(bridge, envId, socketId)
        val service = client.settingsSuite

        // An app event routine is listed read-only, and never faked as 09:00 Mon-Fri.
        val snap = (service.loadSnapshot() as M4CResult.Success).value
        assertEquals(listOf("st-interval", "st-app-event"), snap.scheduledTasks.map { it.id })
        val catalog = (service.loadScheduledTaskEditorData() as M4CResult.Success).value
        assertEquals(listOf("st-interval", "st-app-event"), catalog.tasks.map { it.id })
        assertEquals(listOf(null, ScheduledTaskReadOnlyTrigger.AppEvent("github")), catalog.tasks.map { it.readOnlyTrigger })
        assertTrue(catalog.tasks.first().schedule is ScheduledTaskSchedule.Interval)

        // Updating a webhook routine via upsertScheduledTask MUST omit projectId, boundThreadId, and webhook schedule
        bridge.sentRpcs.clear()
        val updateRes = service.upsertScheduledTask(
            envId,
            ScheduledTaskUpsertRequest(
                id = "st-wh-1",
                requireExisting = true,
                title = "Webhook updated",
                prompt = "Triage",
                projectId = "proj-1",
                threadId = "thr-bound-1",
                modelSelection = ScheduledTaskModelSelection("claude", "claude-opus-4"),
                workspaceStrategy = ScheduledTaskWorkspaceStrategy.Root,
                runtimeMode = ScheduledTaskRuntimeMode.FULL_ACCESS,
                enabled = true,
                schedule = ScheduledTaskSchedule.Webhook(
                    signature = WebhookSignatureConfig("X-Hub-Signature-256", "hex", "sha256="),
                ),
            ),
        )
        assertTrue("update_scheduled_task should succeed: $updateRes", updateRes is M4CResult.Success)
        val updateParams = JSONObject(bridge.sentRpcs.last { it.method == "update_scheduled_task" }.paramsJson)
        assertEquals("st-wh-1", updateParams.getString("scheduledTaskId"))
        assertFalse("closed_update_scheduled_task forbids projectId", updateParams.has("projectId"))
        assertFalse("phone_policy_routines forbids boundThreadId on update", updateParams.has("boundThreadId"))
        assertFalse("phone_policy_routines forbids webhook schedule on update", updateParams.has("schedule"))

        // Creating a webhook routine on phone MUST be gated desktop-only (never send LocalUiOnly create_scheduled_task)
        bridge.sentRpcs.clear()
        val createWh = service.upsertScheduledTask(
            envId,
            ScheduledTaskUpsertRequest(
                id = null,
                requireExisting = false,
                title = "New webhook",
                prompt = "Triage",
                projectId = "proj-1",
                modelSelection = ScheduledTaskModelSelection("claude", "claude-opus-4"),
                workspaceStrategy = ScheduledTaskWorkspaceStrategy.Root,
                runtimeMode = ScheduledTaskRuntimeMode.FULL_ACCESS,
                enabled = true,
                schedule = ScheduledTaskSchedule.Webhook(),
            ),
        )
        assertTrue("Creating webhook routine on mobile must fail desktop-only", createWh is M4CResult.Failure)
        assertFalse("Must never send LocalUiOnly create_scheduled_task with webhook schedule", bridge.sentRpcs.any { it.method == "create_scheduled_task" })

        // Patching ONLY a webhook schedule via updateScheduledTask must not send webhook schedule
        bridge.sentRpcs.clear()
        val patchWh = service.updateScheduledTask(
            envId,
            "st-wh-1",
            SettingsTaskPatch(schedule = ScheduledTaskSchedule.Webhook()),
        )
        assertTrue("Patching webhook schedule alone on mobile must fail desktop-only", patchWh is M4CResult.Failure)
        assertFalse("Must never send LocalUiOnly update_scheduled_task with webhook schedule", bridge.sentRpcs.any { it.method == "update_scheduled_task" })

        // loadScheduledTaskBranches must never fall back to relative cwd="."
        bridge.sentRpcs.clear()
        val missingProjectBranches = service.loadScheduledTaskBranches(envId, "proj-missing", "")
        assertTrue("Missing project must fail cleanly instead of sending cwd='.'", missingProjectBranches is M4CResult.Failure)
        assertFalse("Must never send list_refs with cwd='.'", bridge.sentRpcs.any { it.method == "list_refs" })
    }

    @Test
    fun p0_22_strictlyLocalUiOnlyFramesAndSettingsKeysAreGatedDesktopOnly() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { _ -> true to "{}" }
        val envId = "env-uuid-1111-2222-3333-444444444444"
        val (client, socketId) = attachLiveClient(bridge, dispatcher, envId = envId)
        seedHostSettingsAndBots(bridge, envId, socketId)
        val service = client.settingsSuite
        service.loadSnapshot()
        bridge.sentRpcs.clear()

        // Environment detail must surface desktop-only capability flags & read worktreeCleanup
        val detail = (service.loadEnvironmentDetail(envId) as M4CResult.Success).value!!
        assertEquals(8, detail.worktreeCleanup.worktreeKeepRecent)
        assertEquals(30, detail.worktreeCleanup.worktreeAfterDays)
        assertFalse("Worktree cleanup settings are LocalUiOnly on phones", detail.canUpdateSettings)
        assertFalse("Provider updates are LocalUiOnly on phones", detail.canManageProviders)
        assertFalse("Storage cleanup is LocalUiOnly on phones", detail.capabilities.storageCleanup)
        assertEquals("desktop-managed", detail.capabilities.serverSelfUpdate)

        // Canonical worktreeCleanup patch encoder uses "worktreeCleanup" (NEVER misplaced under "storageCleanup")
        val liveService = service as LiveSettingsSuiteService
        val encodedWc = liveService.encodeWorktreeCleanupSettingsPayload(WorktreeCleanupPatch(worktreeOnArchive = false))
        assertTrue("WorktreeCleanupPatch must live under worktreeCleanup", encodedWc.has("worktreeCleanup"))
        assertFalse("WorktreeCleanupPatch must NEVER be misplaced under storageCleanup", encodedWc.has("storageCleanup"))
        assertFalse(encodedWc.getJSONObject("worktreeCleanup").getBoolean("worktreeOnArchive"))

        // Disable Host is a local device override (iOS seq 818 parity) and NEVER sends a Pen RPC.
        assertTrue(service.setEnvironmentEnabled(envId, false) is M4CResult.Success)
        assertTrue(service.setEnvironmentEnabled(envId, true) is M4CResult.Success)
        // All LocalUiOnly RPC methods must be gated and NEVER sent over Pen
        assertTrue(service.updateWorktreeCleanup(envId, WorktreeCleanupPatch(worktreeOnArchive = false)) is M4CResult.Failure)
        assertTrue(service.respondWorktreeCleanupPreview(envId, "prev-1", "confirm") is M4CResult.Failure)
        assertTrue(service.updateEnvironmentServer(envId, "2.6.0") is M4CResult.Failure)
        assertTrue(service.updateEnvironmentProvider(envId, "claude", "claude") is M4CResult.Failure)
        assertTrue(service.rotateScheduledTaskWebhookToken(envId, "st-wh-1") is M4CResult.Failure)

        // Checklist state stays local on mobile (NEVER sends LocalUiOnly client_settings_update)
        val dismissed = service.setChecklistDismissed(true)
        assertTrue(dismissed is M4CResult.Success)
        assertTrue((dismissed as M4CResult.Success).value.checklist.dismissed)
        val reset = service.resetChecklistProgress()
        assertTrue(reset is M4CResult.Success)
        assertFalse((reset as M4CResult.Success).value.checklist.dismissed)

        // LocalUiOnly update_settings keys must be gated desktop-only and NEVER sent
        for (controlId in listOf(
            SettingsControlIds.THREAD_RESUME_LIMITS,
            SettingsControlIds.THREAD_SNOOZE,
            SettingsControlIds.THREAD_AUTO_SETTLE_MERGED,
            SettingsControlIds.SERVER_AWAKE,
            SettingsControlIds.SERVER_UPDATES,
            SettingsControlIds.GOAT_BOT_AUTO_WORKER,
        )) {
            val r = service.apply(SettingsMutation.Toggle(controlId, true))
            assertTrue("LocalUiOnly toggle $controlId must be gated desktop-only", r is M4CResult.Failure)
        }

        val forbiddenSent = bridge.sentRpcs.map { it.method }.filter {
            it in setOf(
                "run_storage_cleanup",
                "patch_mcp_server",
                "client_settings_update",
                "set_machine_enabled",
                "respond_worktree_cleanup_preview",
                "fleet_update_apply",
                "update_provider",
                "rotate_webhook_token",
                "update_settings",
                "list_bots",
            )
        }
        assertTrue("Strictly LocalUiOnly frames must NEVER be sent over Pen! Sent: $forbiddenSent", forbiddenSent.isEmpty())
    }

    @Test
    fun p0_21_connectorsFullPenHttpWiringToggleReconsentOauthLoginAndNoPatchMcpServer() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { _ -> true to "{}" }
        val envId = "env-uuid-1111-2222-3333-444444444444"
        val httpCalls = mutableListOf<RecordedHttp>()
        var botScope404 = false
        var oauthLoginStatus = 200
        val (client, socketId) = attachLiveClient(bridge, dispatcher, envId = envId) { method, path, body ->
            httpCalls.add(RecordedHttp(method, path, body))
            when {
                method == "GET" && path == "/api/connectors/snapshot" -> 200 to JSONObject()
                    .put(
                        "connectors",
                        JSONArray()
                            .put(
                                JSONObject()
                                    .put("id", "github-mcp")
                                    .put("displayName", "GitHub MCP")
                                    .put("onboardingState", "needs_reconsent")
                                    .put("enabled", true)
                                    .put("surfaceHash", "sha256-surface-abc")
                                    .put("spec", JSONObject().put("tierKind", "mcp").put("oauth_supported", true)),
                            )
                            .put(
                                JSONObject()
                                    .put("id", "linear-mcp")
                                    .put("displayName", "Linear MCP")
                                    .put("onboardingState", "needs_auth")
                                    .put("enabled", true)
                                    .put("surfaceHash", "sha256-surface-lin")
                                    .put("spec", JSONObject().put("tierKind", "mcp").put("oauth_supported", true)),
                            ),
                    )
                    .put(
                        "pendingApprovals",
                        JSONArray().put(
                            JSONObject()
                                .put("kind", "external_action")
                                .put("approvalId", "apr-ext-1")
                                .put("approvalHash", "hash-ext-1")
                                .put("connectorId", "linear-mcp")
                                .put("toolName", "create_issue")
                                .put("recipientOrTarget", "ENG-42")
                                .put("argumentsPreview", "{\"title\":\"Fix bug\"}"),
                        ),
                    )
                    .toString()
                method == "GET" && path == "/api/connectors/bots" -> 200 to JSONObject()
                    .put(
                        "bots",
                        JSONArray()
                            .put(
                                JSONObject()
                                    .put("botId", "atlas-main")
                                    .put(
                                        "connectors",
                                        JSONObject()
                                            .put("defaultAccess", "off")
                                            .put(
                                                "connectors",
                                                JSONObject().put("github-mcp", JSONObject().put("access", "read_write")),
                                            ),
                                    ),
                            )
                            .put(
                                JSONObject()
                                    .put("botId", "bot-reviewer")
                                    .put(
                                        "connectors",
                                        JSONObject()
                                            .put("defaultAccess", "off")
                                            .put(
                                                "connectors",
                                                JSONObject().put("linear-mcp", JSONObject().put("access", "read_write")),
                                            ),
                                    ),
                            ),
                    )
                    .toString()
                method == "POST" && path == "/api/connectors/update" -> 200 to JSONObject().put("connector", JSONObject().put("id", "github-mcp")).toString()
                method == "POST" && path == "/api/connectors/oauth/login" -> {
                    if (oauthLoginStatus == 412) {
                        412 to JSONObject()
                            .put("code", "mobile_oauth_redirect_unconfigured")
                            .put("message", "Configure GOAT2_MCP_OAUTH_MOBILE_REDIRECT_URI or complete OAuth on desktop.")
                            .toString()
                    } else {
                        200 to JSONObject()
                            .put("server", "linear-mcp")
                            .put("authorizationUrl", "https://linear.app/oauth/authorize?state=xyz")
                            .put("expiresAtMs", 1_900_000_000_000L)
                            .toString()
                    }
                }
                method == "POST" && path == "/api/connectors/oauth/complete" -> 200 to JSONObject().put("server", "linear-mcp").put("connected", true).toString()
                method == "POST" && path == "/api/connectors/vault-secret" -> 200 to JSONObject().put("stored", true).toString()
                method == "POST" && path == "/api/connectors/approvals/approve" -> 200 to JSONObject().put("decided", true).toString()
                method == "POST" && path == "/api/connectors/bot-scope" ->
                    if (botScope404) 404 to "{}" else 200 to JSONObject().put("ok", true).toString()
                else -> 404 to "{}"
            }
        }
        seedHostSettingsAndBots(bridge, envId, socketId, mainBotId = "atlas-main")
        val service = client.settingsSuite

        // Snapshot hydrates connectors, bot-level access from /api/connectors/bots, and external_action approvals
        val snap = (service.loadSnapshot() as M4CResult.Success).value
        val gh = snap.connectors.first { it.id == "github-mcp" }
        assertEquals(SettingsConnectorStatus.NEEDS_RECONSENT, gh.status)
        assertEquals(SettingsConnectorAccess.READ_WRITE, gh.access)
        assertTrue("external_action approval must be parsed", snap.connectorApprovals.any { it.id == "apr-ext-1" && it.name == "create_issue" })

        // Toggle connector enabled -> POST /api/connectors/update { connectorId, enabled: false } (NOT bot-scope, NOT patch_mcp_server!)
        httpCalls.clear()
        val toggled = service.apply(SettingsMutation.Act(SettingsControlIds.CONNECTOR_TOGGLE_PREFIX + "github-mcp"))
        assertTrue("connector.toggle must succeed: $toggled", toggled is M4CResult.Success)
        val toggleCall = httpCalls.firstOrNull { it.method == "POST" && it.path == "/api/connectors/update" }
        assertNotNull("connector.toggle must call POST /api/connectors/update", toggleCall)
        val toggleBody = JSONObject(toggleCall!!.body!!)
        assertEquals("github-mcp", toggleBody.getString("connectorId"))
        assertFalse(toggleBody.getBoolean("enabled"))

        // Reconsent connector -> POST /api/connectors/update { connectorId, reconsent: true, expectedSurfaceHash }
        httpCalls.clear()
        val reconsented = service.apply(SettingsMutation.Act(SettingsControlIds.CONNECTOR_RECONSENT_PREFIX + "github-mcp"))
        assertTrue("connector.reconsent must succeed: $reconsented", reconsented is M4CResult.Success)
        val reconsentCall = httpCalls.firstOrNull { it.method == "POST" && it.path == "/api/connectors/update" }
        assertNotNull("connector.reconsent must call POST /api/connectors/update", reconsentCall)
        val reconsentBody = JSONObject(reconsentCall!!.body!!)
        assertEquals("github-mcp", reconsentBody.getString("connectorId"))
        assertTrue(reconsentBody.getBoolean("reconsent"))
        assertEquals("sha256-surface-abc", reconsentBody.getString("expectedSurfaceHash"))

        // OAuth login on NEEDS_SIGN_IN connector -> POST /api/connectors/oauth/login { server, returnToMobileApp: true, mobileScheme }
        // AND launches Intent.ACTION_VIEW for the returned authorizationUrl!
        httpCalls.clear()
        val shadowApp = Shadows.shadowOf(RuntimeEnvironment.getApplication())
        while (shadowApp.nextStartedActivity != null) { /* drain prior intents */ }
        val oauthRes = service.apply(SettingsMutation.Act(SettingsControlIds.CONNECTOR_OAUTH_LOGIN_PREFIX + "linear-mcp"))
        assertTrue("OAuth login must succeed: $oauthRes", oauthRes is M4CResult.Success)
        val oauthCall = httpCalls.firstOrNull { it.method == "POST" && it.path == "/api/connectors/oauth/login" }
        assertNotNull("OAuth sign-in must call POST /api/connectors/oauth/login", oauthCall)
        val oauthBody = JSONObject(oauthCall!!.body!!)
        assertEquals("linear-mcp", oauthBody.getString("server"))
        assertTrue(oauthBody.getBoolean("returnToMobileApp"))
        assertEquals(BuildConfig.APP_SCHEME, oauthBody.getString("mobileScheme"))
        assertEquals(
            "https://linear.app/oauth/authorize?state=xyz",
            (service as LiveSettingsSuiteService).lastConnectorOAuthUrl("linear-mcp"),
        )
        val startedIntent = shadowApp.nextStartedActivity
        assertNotNull("OAuth login must launch browser Intent.ACTION_VIEW", startedIntent)
        assertEquals(Intent.ACTION_VIEW, startedIntent.action)
        assertEquals("https://linear.app/oauth/authorize?state=xyz", startedIntent.dataString)
        assertTrue(startedIntent.hasCategory(Intent.CATEGORY_BROWSABLE))

        // Manual OAuth callback completion -> POST /api/connectors/oauth/complete { state, code }
        httpCalls.clear()
        val completeRes = service.apply(SettingsMutation.CompleteConnectorOAuth("st-cb-1", "code-cb-2"))
        assertTrue("CompleteConnectorOAuth must succeed: $completeRes", completeRes is M4CResult.Success)
        val completeCall = httpCalls.firstOrNull { it.method == "POST" && it.path == "/api/connectors/oauth/complete" }
        assertNotNull(completeCall)
        assertEquals("st-cb-1", JSONObject(completeCall!!.body!!).getString("state"))
        assertEquals("code-cb-2", JSONObject(completeCall.body!!).getString("code"))

        // Vault secret save -> POST /api/connectors/vault-secret { connectorId, slotName, value }
        httpCalls.clear()
        val secretRes = service.apply(SettingsMutation.SaveConnectorSecret("linear-mcp", "api_key", "lin_secret_val"))
        assertTrue("SaveConnectorSecret must succeed: $secretRes", secretRes is M4CResult.Success)
        val secretCall = httpCalls.firstOrNull { it.method == "POST" && it.path == "/api/connectors/vault-secret" }
        assertNotNull(secretCall)
        val secretBody = JSONObject(secretCall!!.body!!)
        assertEquals("linear-mcp", secretBody.getString("connectorId"))
        assertEquals("api_key", secretBody.getString("slotName"))
        assertEquals("lin_secret_val", secretBody.getString("value"))

        // Explicit botId on SetConnectorAccess routes to /api/connectors/bot-scope AND keeps selected bot's access on refresh
        httpCalls.clear()
        val scopedRes = service.apply(SettingsMutation.SetConnectorAccess("linear-mcp", SettingsConnectorAccess.READ_WRITE, botId = "bot-reviewer"))
        assertTrue(scopedRes is M4CResult.Success)
        val scopedBody = JSONObject(httpCalls.first { it.path == "/api/connectors/bot-scope" }.body!!)
        assertEquals("bot-reviewer", scopedBody.getString("botId"))
        assertEquals("linear-mcp", scopedBody.getString("connectorId"))
        assertEquals("read_write", scopedBody.getString("access"))
        val scopedSnap = (scopedRes as M4CResult.Success).value
        assertEquals(
            "Selected non-main bot access must not revert to main bot access after mutation",
            SettingsConnectorAccess.READ_WRITE,
            scopedSnap.connectors.first { it.id == "linear-mcp" }.access,
        )

        // 412 mobile_oauth_redirect_unconfigured surfaces a clean message (never "Device request failed")
        oauthLoginStatus = 412
        val oauth412 = service.apply(SettingsMutation.Act(SettingsControlIds.CONNECTOR_RECONSENT_PREFIX + "linear-mcp"))
        assertTrue("412 must return Failure", oauth412 is M4CResult.Failure)
        val oauthErr = (oauth412 as M4CResult.Failure).error.message
        assertTrue("412 message should mention redirect/desktop guidance, got: $oauthErr", oauthErr.contains("GOAT2_MCP_OAUTH_MOBILE_REDIRECT_URI") || oauthErr.contains("Desktop", ignoreCase = true))
        assertFalse("Must never leak generic device preview error: $oauthErr", oauthErr.contains("Device request failed", ignoreCase = true))

        // Deny external_action approval -> POST /api/connectors/approvals/approve { approve: false }
        httpCalls.clear()
        val denied = service.apply(SettingsMutation.Act("connector.deny.apr-ext-1"))
        assertTrue(denied is M4CResult.Success)
        val denyBody = JSONObject(httpCalls.first { it.path == "/api/connectors/approvals/approve" }.body!!)
        assertEquals("apr-ext-1", denyBody.getString("approvalId"))
        assertEquals("hash-ext-1", denyBody.getString("approvalHash"))
        assertFalse(denyBody.getBoolean("approve"))

        // When /api/connectors/bot-scope returns 404, NEVER fall back to LocalUiOnly patch_mcp_server!
        bridge.sentRpcs.clear()
        botScope404 = true
        val scopeFail = service.apply(SettingsMutation.SetConnectorAccess("github-mcp", SettingsConnectorAccess.READ))
        assertTrue("404 on /api/connectors/bot-scope must return Failure, never fall back to patch_mcp_server", scopeFail is M4CResult.Failure)
        assertFalse("patch_mcp_server must NEVER be called!", bridge.sentRpcs.any { it.method == "patch_mcp_server" })
    }

    @Test
    fun p0_20_accountLogoutAndUnbind403SurfaceRemoteSelfLockoutMessageCleanly() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { _ -> true to "{}" }
        val envId = "env-uuid-1111-2222-3333-444444444444"
        val (client, socketId) = attachLiveClient(bridge, dispatcher, envId = envId) { method, path, _ ->
            when {
                method == "GET" && path == "/api/account/status" -> 200 to JSONObject()
                    .put("authenticated", true)
                    .put("status", "signed_in")
                    .put("meshBound", true)
                    .put("account", JSONObject().put("accountId", "acct_1").put("email", "avery@example.com"))
                    .toString()
                method == "POST" && (path == "/api/account/logout" || path == "/api/account/unbind") -> 403 to JSONObject()
                    .put("error", "REMOTE_SELF_LOCKOUT_BLOCKED")
                    .put("message", "A remote caller cannot log out, unbind, or switch the account on this machine.")
                    .toString()
                else -> 404 to "{}"
            }
        }
        seedHostSettingsAndBots(bridge, envId, socketId)
        val service = client.settingsSuite
        val loaded = (service.loadSnapshot() as M4CResult.Success).value
        assertTrue(loaded.account.signedIn)
        assertTrue(loaded.account.meshBound)

        val logoutRes = service.apply(SettingsMutation.RunConfirmed(SettingsConfirmation.SignOut("Avery", "Mac Studio")))
        assertTrue("403 logout must return Failure", logoutRes is M4CResult.Failure)
        val logoutMsg = (logoutRes as M4CResult.Failure).error.message
        assertTrue("Logout 403 must surface clear desktop-only lockout message, got: $logoutMsg", logoutMsg.contains("remote caller", ignoreCase = true) || logoutMsg.contains("Desktop", ignoreCase = true))
        assertFalse("Must never leak generic Device request failed message: $logoutMsg", logoutMsg.contains("Device request failed", ignoreCase = true))

        val unbindRes = service.apply(SettingsMutation.RunConfirmed(SettingsConfirmation.UnbindMesh("Mac Studio")))
        assertTrue("403 unbind must return Failure", unbindRes is M4CResult.Failure)
        val unbindMsg = (unbindRes as M4CResult.Failure).error.message
        assertTrue("Unbind 403 must surface clear desktop-only lockout message, got: $unbindMsg", unbindMsg.contains("remote caller", ignoreCase = true) || unbindMsg.contains("Desktop", ignoreCase = true))
        assertFalse("Must never leak generic Device request failed message: $unbindMsg", unbindMsg.contains("Device request failed", ignoreCase = true))

        // Account remains signedIn & meshBound after 403 lockout refusal
        val afterLockout = (service.loadSnapshot() as M4CResult.Success).value
        assertTrue("403 logout must not clear signedIn", afterLockout.account.signedIn)
        assertTrue("403 unbind must not clear meshBound", afterLockout.account.meshBound)
    }

    @Test
    fun p0_22_fleetUpdateCheckSendsLocalHostAndSigningSecretRotationReadsCanonicalField() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val envId = "env-uuid-1111-2222-3333-444444444444"
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "fleet_update_check" -> true to JSONObject().put(
                    "fleetUpdateCheck",
                    JSONObject().put(
                        "appAndServers",
                        JSONArray().put(
                            JSONObject()
                                .put("id", envId)
                                .put("isLocal", true)
                                .put("currentVersion", "2.5.0")
                                .put("availableVersion", "2.6.0")
                                .put("updateAvailable", true)
                                .put("platform", "linux"),
                        ),
                    ),
                ).toString()
                "rotate_scheduled_task_webhook_token" -> true to JSONObject().put(
                    "scheduledTaskWebhookRotation",
                    JSONObject()
                        .put("webhookSecretOnce", "whsec_canonical_999")
                        .put("secretAlreadyRevealed", false),
                ).toString()
                else -> true to "{}"
            }
        }
        val (client, socketId) = attachLiveClient(bridge, dispatcher, envId = envId)
        seedHostSettingsAndBots(bridge, envId, socketId)
        val service = client.settingsSuite

        val checkRes = service.checkEnvironmentUpdate(envId)
        assertTrue(checkRes is M4CResult.Success)
        assertEquals("2.6.0", (checkRes as M4CResult.Success).value)
        val checkParams = JSONObject(bridge.sentRpcs.last { it.method == "fleet_update_check" }.paramsJson)
        assertEquals("local", checkParams.getJSONArray("hosts").getString(0))
        assertFalse(checkParams.has("machine"))

        val rotRes = service.rotateScheduledTaskWebhookSecret(envId, "st-signed-1")
        assertTrue(rotRes is M4CResult.Success)
        assertEquals("whsec_canonical_999", (rotRes as M4CResult.Success).value.webhookSecretOnce)
        assertFalse("rotate_webhook_token must never be called", bridge.sentRpcs.any { it.method == "rotate_webhook_token" })
        val rotRpc = bridge.sentRpcs.last { it.method == "rotate_scheduled_task_webhook_token" }
        assertEquals("st-signed-1", JSONObject(rotRpc.paramsJson).getString("scheduledTaskId"))
    }
}
