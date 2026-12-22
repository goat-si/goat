package si.goat.mobile.features

import android.content.Context
import android.content.res.Configuration
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.w3c.dom.Element
import si.goat.mobile.BuildConfig
import si.goat.mobile.FakeNativeClientBridge
import si.goat.mobile.R
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.features.settings.LiveSettingsSuiteRuntimeBindings
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.core.i18n.AndroidSettingsAppLocaleStore
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskModelSelection
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskRuntimeMode
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskSchedule
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskUpsertRequest
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskWorkspaceStrategy
import si.goat.mobile.features.settings.SettingsAccountPlan
import si.goat.mobile.features.settings.notifications.SettingsAgentAlertScope
import si.goat.mobile.features.settings.SettingsConfirmation
import si.goat.mobile.features.settings.SettingsConnectorAccess
import si.goat.mobile.features.settings.SettingsConnectorStatus
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.SettingsDecisionState
import si.goat.mobile.features.settings.SettingsDesktopGrace
import si.goat.mobile.features.settings.SettingsFinishedTurnAlerts
import si.goat.mobile.features.settings.SettingsFollowUpBehavior
import si.goat.mobile.features.settings.SettingsLocale
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.SettingsNotificationPermission
import si.goat.mobile.features.settings.SettingsProjectGrouping
import si.goat.mobile.features.settings.notifications.SettingsReturnKeyBehavior
import si.goat.mobile.features.settings.SettingsScope
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.SettingsSurface
import si.goat.mobile.features.settings.diagnostics.SettingsThreadStreamDiagnosticsRegistry
import si.goat.mobile.features.settings.SettingsToolCallVisibility
import si.goat.mobile.features.settings.SettingsSuiteViewModelHolder
import si.goat.mobile.features.settings.scheduledtasks.WebhookFilterOp
import si.goat.mobile.features.settings.scheduledtasks.WebhookFilterValue
import si.goat.mobile.features.settings.scheduledtasks.WebhookSignatureConfig
import java.io.File
import java.util.Locale
import javax.xml.XMLConstants
import javax.xml.parsers.DocumentBuilderFactory

/**
 * Red-first verification suite for Android-TF5-F:
 * - S10-01: Full SettingsSuiteSnapshot hydration (~20 domains, local pref read-back, version, scope/remote routing)
 * - S10-02: Real destructive confirmation RPC dispatch (never blindly calling run_storage_cleanup)
 * - S10-03: Real cloud account state + account deletion + web session revocation
 * - S3-01: Unlock Settings > GOAT Bot (supportsHome), canonical botId ("goat"), preserve approvedFallbacks
 * - S4-03 & S4-04: Notifications full HostNotificationSettings merge + real permission/test + Decision Inbox/History
 * - S10-04: Scheduled Tasks rotate_scheduled_task_webhook_token + scheduledTaskWebhookRotation + scheduledTaskId + real schedule
 * - S10-06: Complete Korean i18n (5 missing XML files, 21 bot_profile_* keys, 157+ untranslated entries, 378-key strings.xml parity)
 * - S10-07, S10-09..12: Language binding, Diagnostics thread streams, full loadEnvironmentDetail, voice models, granular connector access
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class LiveTF5FSettingsAndKoreanI18nTest {

    private data class RecordedHttp(
        val method: String,
        val path: String,
        val body: String?,
    )

    private class InMemorySecretStore : SecureSecretStore {
        val map = java.util.concurrent.ConcurrentHashMap<String, String>()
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
                    .put("nodeId", "node-$envId")
                    .put("remoteNoisePubB64", ApprovalCodec.encode(ByteArray(32) { 0x11 }))
                    .put("deviceId", "phone-dev-1")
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
        // Bind via SettingsSuiteViewModelHolder (same path SettingsSuiteDestinations uses in production)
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
                .put("phoneId", "phone-local-01")
                .put(
                    "hello",
                    JSONObject()
                        .put("protocolVersion", 2)
                        .put("hostVersion", "2.4.1-nightly")
                        .put("capabilities", JSONArray().put("host_memory").put("artifacts").put("goat_bot_home")),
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
        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject()
                .put("type", "host_status")
                .put("contractsVersion", 14)
                .put("pressure", JSONObject().put("level", "nominal"))
                .put("disk", JSONObject().put("level", "nominal"))
                .put("admission", JSONObject().put("blocked", false))
                .put("poolMain", JSONObject().put("botId", "goat").put("nodeId", envId))
                .toString(),
        )
        runCurrent()
        return client to socketId
    }

    private fun seedStandardHostFrames(
        bridge: FakeNativeClientBridge,
        envId: String = "env-hub-1",
        socketId: String = "pen-$envId-1",
    ) {
        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject()
                .put("type", "settings")
                .put(
                    "settings",
                    JSONObject()
                        .put("autoResumeLimitedThreads", true)
                        .put("snoozeLimitedThreads", true)
                        .put("sidebarAutoSettleOnMerge", true)
                        .put("promptSuggestions", false)
                        .put("keepAwakeWhileAgentsWork", true)
                        .put("automaticServerUpdates", true)
                        .put("goatBotAlerts", "needs_you")
                        .put(
                            "notifications",
                            JSONObject()
                                .put("agentScope", "owned_agents_only")
                                .put(
                                    "quietHours",
                                    JSONObject()
                                        .put("enabled", true)
                                        .put("start", "23:00")
                                        .put("end", "07:00"),
                                )
                                .put("turnCompleteMode", "long_only")
                                .put("phoneOnlyWhenAway", true)
                                .put("awayAfterSecs", 120)
                                .put("heldEscalationSecs", 30)
                                .put("muteExemptNeedsYou", false),
                        )
                        .put(
                            "storageCleanup",
                            JSONObject()
                                .put("worktreeKeepRecent", 5)
                                .put("worktreeAfterDays", 21)
                                .put("worktreeOnArchive", false)
                                .put("worktreeSnapshotChanges", true)
                                .put("worktreeSnapshotDays", 45)
                                .put("worktreeCleanupPreview", false),
                        ),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject()
                .put("type", "projects")
                .put(
                    "projects",
                    JSONArray().put(
                        JSONObject()
                            .put("id", "proj-goat")
                            .put("title", "goat")
                            .put("workspaceRoot", "/Users/avery/Developer/goat")
                            .put("pinned", true)
                            .put("archived", false),
                    ),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            envId,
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
                                        .put("version", "1.2.3")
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
                                        .put("version", "0.9.1")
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
                        .put("botId", "goat")
                        .put("role", "main")
                        .put("name", "GOAT Bot")
                        .put("purpose", "Chief of staff")
                        .put("sessionThreadId", "thr-goat-main")
                        .put("defaultModelSelection", JSONObject().put("instanceId", "claude").put("model", "claude-opus-4")),
                )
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
                        .put("botId", "bot-reviewer")
                        .put("role", "member")
                        .put("name", "Code Reviewer")
                        .put("purpose", "Reviews PRs")
                        .put("sessionThreadId", "thr-bot-rev"),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject()
                .put("type", "card_changed")
                .put("subId", "sub-cards-1")
                .put(
                    "card",
                    JSONObject()
                        .put("id", "thr-archived-1")
                        .put("title", "Old migration")
                        .put("projectId", "proj-goat")
                        .put("branch", "chore/old")
                        .put("archivedAt", "2026-12-19T12:00:00Z")
                        .put("updatedAt", "2026-12-19T12:00:00Z"),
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
        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject()
                .put("type", "inbox")
                .put(
                    "items",
                    JSONArray().put(
                        JSONObject()
                            .put("id", "dec-1")
                            .put("source", "decision")
                            .put("title", "Approve prod deploy?")
                            .put("context", "Release 2.4.1 ready")
                            .put("status", "open")
                            .put("humanRequired", true)
                            .put("from", JSONObject().put("threadId", "thr-deploy").put("threadTitle", "Deploy")),
                    ),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject()
                .put("type", "fleet_summary")
                .put(
                    "machines",
                    JSONArray()
                        .put(
                            JSONObject()
                                .put("nodeId", envId)
                                .put("name", "Mac Studio")
                                .put("state", "online")
                                .put("isLocal", true),
                        )
                        .put(
                            JSONObject()
                                .put("nodeId", "node-linux-2")
                                .put("name", "Linux Box")
                                .put("state", "online")
                                .put("isLocal", false),
                        ),
                )
                .toString(),
        )
    }

    @Test
    fun s10_01_loadSnapshot_hydratesAllDomainsAndReadsBackLocalPrefs() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "list_scheduled_tasks" -> true to JSONObject().put(
                    "scheduledTasks",
                    JSONArray().put(
                        JSONObject()
                            .put("scheduledTaskId", "st-1")
                            .put("title", "Nightly sweep")
                            .put("prompt", "Check CI")
                            .put("enabled", true)
                            .put("schedule", JSONObject().put("type", "interval").put("everyMs", 300_000L)),
                    ),
                ).toString()
                "memory_list_files" -> true to JSONObject().put(
                    "memoryFiles",
                    JSONArray().put(
                        JSONObject()
                            .put("path", "USER.md")
                            .put("title", "User preferences")
                            .put("kind", "user"),
                    ),
                ).toString()
                "bot_channel" -> true to JSONObject().put(
                    "botChannel",
                    JSONObject().put(
                        "connections",
                        JSONArray().put(
                            JSONObject()
                                .put("connectionId", "ch-slack-1")
                                .put("platform", "slack")
                                .put("status", "connected")
                                .put("displayName", "GOAT Eng"),
                        ),
                    ),
                ).toString()
                else -> true to "{}"
            }
        }
        val (client, socketId) = attachLiveClient(bridge, dispatcher) { method, path, _ ->
            when {
                method == "GET" && path == "/api/account/status" -> 200 to JSONObject()
                    .put("authenticated", true)
                    .put("status", "signed_in")
                    .put("meshBound", true)
                    .put("deletionPending", false)
                    .put("activeRunsCount", 2)
                    .put(
                        "account",
                        JSONObject()
                            .put("accountId", "acct_real_12345678")
                            .put("displayName", "Avery Chen")
                            .put("email", "avery@example.com")
                            .put("provider", "google"),
                    )
                    .put("earlyAccess", JSONObject().put("tier", "pro").put("relayAllowed", true))
                    .toString()
                method == "GET" && path == "/api/account/web-sessions" -> 200 to JSONObject()
                    .put(
                        "sessions",
                        JSONArray().put(
                            JSONObject()
                                .put("sessionId", "ws-abc-123456")
                                .put("origin", "https://app.trygoat.ai")
                                .put("browserLabel", "Chrome on macOS")
                                .put("connected", true),
                        ),
                    )
                    .toString()
                method == "GET" && path == "/api/connectors/snapshot" -> 200 to JSONObject()
                    .put(
                        "connectors",
                        JSONArray().put(
                            JSONObject()
                                .put("id", "google-workspace")
                                .put("displayName", "Google Workspace")
                                .put("onboardingState", "connected")
                                .put("access", "read_only")
                                .put("enabled", true)
                                .put("spec", JSONObject().put("tierKind", "mcp").put("oauth_supported", true)),
                        ),
                    )
                    .toString()
                else -> 404 to "{}"
            }
        }
        seedStandardHostFrames(bridge, socketId = socketId)

        val service: SettingsSuiteService = client.settingsSuite
        // Mutate local-only prefs so we verify read-back
        service.apply(SettingsMutation.Toggle(SettingsControlIds.THREAD_USE_LAST_PROJECT, false))
        service.apply(SettingsMutation.Choose(SettingsControlIds.FOLLOW_UP_BEHAVIOR, SettingsFollowUpBehavior.QUEUE.ordinal))
        service.apply(SettingsMutation.Choose(SettingsControlIds.GROUPING_MODE, SettingsProjectGrouping.SEPARATE.ordinal))
        service.apply(SettingsMutation.Choose(SettingsControlIds.KEYBOARD_RETURN_KEY, SettingsReturnKeyBehavior.INSERT_NEW_LINE.ordinal))
        service.apply(SettingsMutation.Step(SettingsControlIds.THREAD_INACTIVE_DAYS, 14))
        service.apply(SettingsMutation.Choose(SettingsControlIds.THREAD_TOOL_CALLS, SettingsToolCallVisibility.ZEN.ordinal))

        val loaded = service.loadSnapshot()
        assertTrue("loadSnapshot failed: $loaded", loaded is M4CResult.Success)
        val snap = (loaded as M4CResult.Success).value

        val env = snap.environments.first { it.id == "env-hub-1" }
        assertTrue("S3-01: supportsHome must be true on GOAT 2 host", env.supportsHome)
        assertTrue("S10-01: memoryReachable must be true", env.memoryReachable)
        assertTrue("S3-01: SettingsSurface must unlock GOAT Bot", SettingsSurface.resolve(snap.environments, SettingsScope()).goatBotHomeSupported)

        // Hydrated domains
        assertEquals("Avery Chen", snap.account.displayName)
        assertEquals("avery@example.com", snap.account.email)
        assertEquals(SettingsAccountPlan.PRO, snap.account.plan)
        assertEquals(1, snap.webSessions.size)
        assertEquals(1, snap.archived.size)
        assertEquals("Old migration", snap.archived.first().title)
        assertEquals(1, snap.memory.size)
        assertEquals("USER.md", snap.memory.first().path)
        assertEquals(1, snap.channels.size)
        assertEquals("GOAT Eng", snap.channels.first().workspaceLabel)
        assertEquals(1, snap.connectors.size)
        assertEquals(SettingsConnectorAccess.READ, snap.connectors.first().access)
        assertTrue("projectGroups hydrated", snap.projectGroups.any { it.label == "goat" && it.pinned })
        assertTrue("decisions hydrated", snap.decisions.any { it.id == "dec-1" && it.state == SettingsDecisionState.OPEN })
        assertTrue("devices hydrated", snap.devices.isNotEmpty())
        assertTrue("providers hydrated", snap.providers.any { it.providerName == "Claude" })
        assertTrue("caches hydrated", snap.caches.isNotEmpty())
        assertTrue("about version must be real BuildConfig version", snap.about.versionLabel.contains(BuildConfig.VERSION_NAME))

        // Host settings hydrated
        assertTrue(snap.threadBehavior.resumeAfterUsageLimits)
        assertTrue(snap.threadBehavior.snoozeUntilLimitsReset)
        assertTrue(snap.threadBehavior.autoSettleMerged)
        assertFalse(snap.keyboard.promptSuggestions)
        assertTrue(snap.server.keepAwake)
        assertTrue(snap.server.automaticServerUpdates)
        assertEquals(SettingsAgentAlertScope.OWNED_AGENTS_ONLY, snap.notifications.agentScope)
        assertTrue(snap.notifications.quietHoursEnabled)
        assertEquals("23:00", snap.notifications.quietStart)
        assertEquals("07:00", snap.notifications.quietEnd)
        assertEquals(SettingsFinishedTurnAlerts.LONG_RUNS, snap.notifications.finishedTurns)
        assertEquals(SettingsDesktopGrace.SECONDS_30, snap.notifications.desktopGrace)
        assertTrue(snap.notifications.canWriteNotifications)

        // Local preference read-backs
        assertFalse(snap.threadBehavior.useLastProject)
        assertEquals("The computer owns this value, so the phone must not store its own", 7, snap.threadBehavior.inactiveDays)
        assertEquals(SettingsToolCallVisibility.ZEN, snap.threadBehavior.toolCalls)
        assertEquals(SettingsFollowUpBehavior.QUEUE, snap.followUp)
        assertEquals(SettingsProjectGrouping.SEPARATE, snap.grouping)
        assertEquals(SettingsReturnKeyBehavior.INSERT_NEW_LINE, snap.keyboard.returnKey)

        // GOAT Bot hydrated with canonical botId = "goat"
        assertEquals("goat", snap.goatBot.mainBotId)
        assertEquals("GOAT Bot", snap.goatBot.mainBotName)
        assertEquals("Chief of staff", snap.goatBot.mainBotPurpose)
        assertTrue(snap.goatBot.members.any { it.id == "bot-reviewer" })

        // Scope routing to remote fleet peer attaches machine ref via runtime.resolveTransportAndMachine
        try {
            bridge.sentRpcs.clear()
            LiveSettingsSuiteRuntimeBindings.updateScope(SettingsScope(selectedEnvironmentIds = setOf("node-linux-2")))
            service.apply(SettingsMutation.Toggle(SettingsControlIds.KEYBOARD_PROMPT_SUGGESTIONS, true))
            val remoteRpc = bridge.sentRpcs.last { it.method == "update_settings" }
            assertEquals("env-hub-1", remoteRpc.environmentId)
            val machineObj = JSONObject(remoteRpc.paramsJson).optJSONObject("machine")
            assertNotNull("Remote SettingsScope must route via resolveTransportAndMachine with machine ref", machineObj)
            assertEquals("node-linux-2", machineObj!!.getString("nodeId"))
        } finally {
            LiveSettingsSuiteRuntimeBindings.updateScope(SettingsScope())
        }
    }

    @Test
    fun s10_02_applyRunConfirmed_dispatchesRealRpcPerConfirmationNeverBlindStorageCleanup() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { _ -> true to "{}" }
        val httpCalls = mutableListOf<RecordedHttp>()
        val (client, socketId) = attachLiveClient(bridge, dispatcher) { method, path, body ->
            httpCalls.add(RecordedHttp(method, path, body))
            200 to JSONObject().put("revoked", true).put("unbound", true).put("authenticated", false).toString()
        }
        seedStandardHostFrames(bridge, socketId = socketId)
        val service = client.settingsSuite
        service.loadSnapshot()
        bridge.sentRpcs.clear()
        httpCalls.clear()

        service.apply(SettingsMutation.RunConfirmed(SettingsConfirmation.ForgetMemory("USER.md")))
        service.apply(SettingsMutation.RunConfirmed(SettingsConfirmation.ArchiveBot("bot-reviewer", "Code Reviewer")))
        service.apply(SettingsMutation.RunConfirmed(SettingsConfirmation.ResetBotMemory("goat", "GOAT Bot")))
        service.apply(SettingsMutation.RunConfirmed(SettingsConfirmation.RemoveProject("goat")))
        service.apply(SettingsMutation.RunConfirmed(SettingsConfirmation.RemoveCheckout("proj-goat", "proj-goat", "env-hub-1", "/tmp/goat")))
        service.apply(SettingsMutation.RunConfirmed(SettingsConfirmation.DeleteArchivedThread("thr-archived-1", "env-hub-1", "Old migration")))
        service.apply(SettingsMutation.RunConfirmed(SettingsConfirmation.ClearEnvironmentCache("env-hub-1", "Mac Studio")))
        service.apply(SettingsMutation.RunConfirmed(SettingsConfirmation.ClearAllCaches))
        service.apply(SettingsMutation.RunConfirmed(SettingsConfirmation.RevokeDevice("node-linux-2", "Linux Box")))
        service.apply(SettingsMutation.RunConfirmed(SettingsConfirmation.SignOut("Avery", "Mac Studio")))
        service.apply(SettingsMutation.RunConfirmed(SettingsConfirmation.UnbindMesh("Mac Studio")))
        service.apply(
            SettingsMutation.RunConfirmed(
                SettingsConfirmation.AllowBackupModel(
                    bot = "GOAT Bot",
                    model = "gpt-5",
                    provider = "codex",
                    fromProvider = "claude",
                ),
            ),
        )

        val rpcMethods = bridge.sentRpcs.map { it.method }
        assertFalse("run_storage_cleanup must NEVER be blindly called for confirmations! Sent: $rpcMethods", "run_storage_cleanup" in rpcMethods)
        assertTrue("ForgetMemory -> memory_forget", "memory_forget" in rpcMethods)
        assertTrue("ArchiveBot -> archive_bot", "archive_bot" in rpcMethods)
        assertTrue("ResetBotMemory -> reset_bot_memory", "reset_bot_memory" in rpcMethods)
        assertTrue("RemoveProject/RemoveCheckout -> delete_project", "delete_project" in rpcMethods)
        assertTrue("DeleteArchivedThread -> delete_thread", "delete_thread" in rpcMethods)
        assertTrue("AllowBackupModel -> update_bot", "update_bot" in rpcMethods)

        val httpPaths = httpCalls.map { "${it.method} ${it.path}" }
        assertTrue("RevokeDevice -> POST /api/account/devices/revoke", "POST /api/account/devices/revoke" in httpPaths)
        assertTrue("SignOut -> POST /api/account/logout", "POST /api/account/logout" in httpPaths)
        assertTrue("UnbindMesh -> POST /api/account/unbind", "POST /api/account/unbind" in httpPaths)
    }

    @Test
    fun s10_03_deleteAccountAndRevokeWebSessionsCallRealAccountEndpoints() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { _ -> true to "{}" }
        val httpCalls = mutableListOf<RecordedHttp>()
        val (client, socketId) = attachLiveClient(bridge, dispatcher) { method, path, body ->
            httpCalls.add(RecordedHttp(method, path, body))
            when {
                method == "POST" && path == "/api/account/web-sessions/revoke" ->
                    200 to JSONObject().put("revoked", true).put("status", "pending_revoke").toString()
                method == "POST" && path == "/api/account/delete" ->
                    200 to JSONObject()
                        .put("deleted", true)
                        .put("completed", true)
                        .put("deletionPending", false)
                        .put("steps", JSONArray().put(JSONObject().put("step", "cloud_account").put("status", "ok")))
                        .put("status", JSONObject().put("authenticated", false).put("meshBound", false))
                        .toString()
                method == "GET" && path == "/api/account/status" ->
                    200 to JSONObject().put("authenticated", true).put("status", "signed_in").put("meshBound", true).toString()
                method == "GET" && path == "/api/account/web-sessions" ->
                    200 to JSONObject().put("sessions", JSONArray()).toString()
                else -> 404 to "{}"
            }
        }
        seedStandardHostFrames(bridge, socketId = socketId)
        val service = client.settingsSuite

        val r1 = service.revokeWebSession("ws-1234567890ab")
        assertTrue("revokeWebSession must succeed: $r1", r1 is M4CResult.Success)
        assertTrue((r1 as M4CResult.Success).value.webSessionsPendingRevokeNotice)
        val revokeOne = httpCalls.last { it.path == "/api/account/web-sessions/revoke" }
        assertEquals("ws-1234567890ab", JSONObject(revokeOne.body!!).getString("sessionId"))

        val rAll = service.revokeAllWebSessions()
        assertTrue("revokeAllWebSessions must succeed: $rAll", rAll is M4CResult.Success)
        val revokeAll = httpCalls.last { it.path == "/api/account/web-sessions/revoke" }
        assertTrue(JSONObject(revokeAll.body!!).getBoolean("all"))

        val del = service.deleteAccount("avery@example.com", "DELETE ACCOUNT")
        assertTrue("deleteAccount must succeed: $del", del is M4CResult.Success)
        assertTrue((del as M4CResult.Success).value.account.deleted)
        val delBody = JSONObject(httpCalls.last { it.path == "/api/account/delete" }.body!!)
        assertTrue(delBody.getBoolean("confirm"))
        assertEquals("DELETE ACCOUNT", delBody.getString("confirmPhrase"))
        assertEquals("avery@example.com", delBody.getString("confirmEmail"))
        assertTrue(delBody.getBoolean("disconnectRelay"))
    }

    @Test
    fun s3_01_goatBotUsesCanonicalGoatIdAndPreservesApprovedFallbacks() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { _ -> true to "{}" }
        val (client, socketId) = attachLiveClient(bridge, dispatcher)
        seedStandardHostFrames(bridge, socketId = socketId)
        val service = client.settingsSuite
        service.loadSnapshot()
        bridge.sentRpcs.clear()

        service.apply(SettingsMutation.UpdateBotProfile("GOAT Prime", "Lead orchestrator"))
        val profileRpc = bridge.sentRpcs.last { it.method == "update_bot" }
        assertEquals("goat", JSONObject(profileRpc.paramsJson).getString("botId"))

        service.apply(SettingsMutation.AddBackupModel("claude:claude-sonnet-4", "claude-sonnet-4", "claude"))
        service.apply(SettingsMutation.AddBackupModel("codex:gpt-5", "gpt-5", "codex"))
        val addSecondRpc = bridge.sentRpcs.last { it.method == "update_bot" }
        val addSecondParams = JSONObject(addSecondRpc.paramsJson)
        assertEquals("goat", addSecondParams.getString("botId"))
        val fallbacksAfterAdd = addSecondParams.getJSONArray("approvedFallbacks")
        assertEquals("Adding second backup model must preserve first", 2, fallbacksAfterAdd.length())
        // Cross-provider entry (codex when primary is claude) carries consent
        val secondEntry = fallbacksAfterAdd.getJSONObject(1)
        assertEquals("bot_fallback", secondEntry.getJSONObject("consent").getString("scope"))

        service.apply(SettingsMutation.RemoveBackupModel("claude:claude-sonnet-4"))
        val removeRpc = bridge.sentRpcs.last { it.method == "update_bot" }
        val fallbacksAfterRemove = JSONObject(removeRpc.paramsJson).getJSONArray("approvedFallbacks")
        assertEquals("Removing one backup model must preserve remaining models", 1, fallbacksAfterRemove.length())
        assertEquals("gpt-5", fallbacksAfterRemove.getJSONObject(0).getJSONObject("selection").getString("model"))
    }

    @Test
    fun s4_03_notificationsMergesFullHostNotificationSettingsAndDispatchesTest() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { _ -> true to "{}" }
        val (client, socketId) = attachLiveClient(bridge, dispatcher)
        seedStandardHostFrames(bridge, socketId = socketId)
        val service = client.settingsSuite
        service.loadSnapshot()
        bridge.sentRpcs.clear()

        service.apply(SettingsMutation.Toggle(SettingsControlIds.NOTIFICATIONS_NEEDS_YOU, true))
        val toggleRpc = bridge.sentRpcs.last { it.method == "update_settings" }
        val notifObj = JSONObject(toggleRpc.paramsJson).getJSONObject("notifications")
        assertTrue(notifObj.getBoolean("muteExemptNeedsYou"))
        assertEquals("Sibling agentScope must not be wiped", "owned_agents_only", notifObj.getString("agentScope"))
        assertEquals("Sibling turnCompleteMode must not be wiped", "long_only", notifObj.getString("turnCompleteMode"))
        assertTrue("Sibling phoneOnlyWhenAway must not be wiped", notifObj.getBoolean("phoneOnlyWhenAway"))
        assertEquals("Sibling heldEscalationSecs must not be wiped", 30, notifObj.getInt("heldEscalationSecs"))
        assertEquals("Sibling awayAfterSecs must not be wiped", 120, notifObj.getInt("awayAfterSecs"))
        assertTrue("Sibling quietHours must not be wiped", notifObj.getJSONObject("quietHours").getBoolean("enabled"))
        assertEquals("23:00", notifObj.getJSONObject("quietHours").getString("start"))

        service.setAgentAlertScope(SettingsAgentAlertScope.ALL_AGENTS)
        val scopeRpc = bridge.sentRpcs.last { it.method == "update_settings" }
        val scopeNotif = JSONObject(scopeRpc.paramsJson).getJSONObject("notifications")
        assertEquals("all_agents", scopeNotif.getString("agentScope"))
        assertTrue("Prior muteExemptNeedsYou write must survive setAgentAlertScope", scopeNotif.getBoolean("muteExemptNeedsYou"))
        assertEquals("long_only", scopeNotif.getString("turnCompleteMode"))

        // Real notification permission + real postSettingsTest dispatch (never hardcoded unattached error)
        val permRes = service.requestNotificationPermission()
        assertTrue(permRes is M4CResult.Success)
        val testRes = service.sendTestNotification()
        assertTrue(
            "sendTestNotification must dispatch via postSettingsTest instead of returning unattached stub: $testRes",
            testRes is M4CResult.Success || (testRes is M4CResult.Failure && !testRes.error.message.contains("not attached")),
        )
    }

    @Test
    fun s4_04_refreshDecisionsRespectsIncludeClosed() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { _ -> true to "{}" }
        val (client, socketId) = attachLiveClient(bridge, dispatcher)
        seedStandardHostFrames(bridge, socketId = socketId)
        val service = client.settingsSuite

        // Initial open decision is hydrated
        val openOnly = (service.refreshDecisions(includeClosed = false) as M4CResult.Success).value
        assertEquals(1, openOnly.decisions.size)
        assertEquals(SettingsDecisionState.OPEN, openOnly.decisions.first().state)

        // Now inbox removes dec-1 (it was answered/closed)
        bridge.emitInboundFrame(
            "env-hub-1",
            socketId,
            JSONObject()
                .put("type", "inbox")
                .put(
                    "items",
                    JSONArray().put(
                        JSONObject()
                            .put("id", "dec-1")
                            .put("source", "decision")
                            .put("title", "Approve prod deploy?")
                            .put("status", "answered")
                            .put("answer", "Yes"),
                    ),
                )
                .toString(),
        )

        val openAfterClose = (service.refreshDecisions(includeClosed = false) as M4CResult.Success).value
        assertTrue("includeClosed=false must exclude closed decisions", openAfterClose.decisions.none { it.state != SettingsDecisionState.OPEN })

        val withClosed = (service.refreshDecisions(includeClosed = true) as M4CResult.Success).value
        assertTrue("includeClosed=true must include closed decision history", withClosed.decisions.any { it.id == "dec-1" && it.state != SettingsDecisionState.OPEN })
    }

    @Test
    fun s10_04_scheduledTaskWebhookRotationAndRealScheduleParsing() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "list_scheduled_tasks" -> true to JSONObject().put(
                    "scheduledTasks",
                    JSONArray()
                        .put(
                            JSONObject()
                                .put("scheduledTaskId", "st-interval-7")
                                .put("title", "CI poll")
                                .put("prompt", "Check CI")
                                .put("enabled", true)
                                .put("schedule", JSONObject().put("type", "interval").put("everyMs", 300_000L)),
                        )
                        .put(
                            JSONObject()
                                .put("scheduledTaskId", "st-webhook-9")
                                .put("title", "Issue webhook")
                                .put("prompt", "Triage issue")
                                .put("enabled", true)
                                .put("webhookUrl", "https://host/webhooks/st-webhook-9")
                                .put("schedule", JSONObject().put("type", "webhook")),
                        ),
                ).toString()
                "rotate_scheduled_task_webhook_token" -> true to JSONObject().put(
                    "scheduledTaskWebhookRotation",
                    JSONObject()
                        .put("webhookSecretOnce", "whsec_live_secret_xyz")
                        .put("secretAlreadyRevealed", false)
                        .put(
                            "task",
                            JSONObject()
                                .put("scheduledTaskId", "st-webhook-9")
                                .put("title", "Issue webhook")
                                .put("prompt", "Triage issue")
                                .put("enabled", true)
                                .put("schedule", JSONObject().put("type", "webhook")),
                        ),
                ).toString()
                else -> true to "{}"
            }
        }
        val (client, socketId) = attachLiveClient(bridge, dispatcher)
        seedStandardHostFrames(bridge, socketId = socketId)
        val service = client.settingsSuite

        val catalog = (service.loadScheduledTaskEditorData() as M4CResult.Success).value
        val intervalTask = catalog.tasks.first { it.id == "st-interval-7" }
        assertTrue("Real interval schedule parsed", intervalTask.schedule is ScheduledTaskSchedule.Interval)
        assertEquals(300_000L, (intervalTask.schedule as ScheduledTaskSchedule.Interval).everyMs)
        val webhookTask = catalog.tasks.first { it.id == "st-webhook-9" }
        assertTrue("Real webhook schedule parsed", webhookTask.schedule is ScheduledTaskSchedule.Webhook)

        val snap = (service.loadSnapshot() as M4CResult.Success).value
        val snapInterval = snap.scheduledTasks.first { it.id == "st-interval-7" }
        assertEquals("Every 5 minutes", snapInterval.scheduleLabel)

        val rotated = service.rotateScheduledTaskWebhookSecret("env-hub-1", "st-webhook-9")
        assertTrue("rotateScheduledTaskWebhookSecret failed: $rotated", rotated is M4CResult.Success)
        val rotVal = (rotated as M4CResult.Success).value
        assertEquals("whsec_live_secret_xyz", rotVal.webhookSecretOnce)
        assertFalse(rotVal.secretAlreadyRevealed)

        val rotRpc = bridge.sentRpcs.last { it.method == "rotate_scheduled_task_webhook_token" }
        assertEquals("st-webhook-9", JSONObject(rotRpc.paramsJson).getString("scheduledTaskId"))
    }

    @Test
    fun s10_07_09_10_11_12_helpersDiagnosticsEnvDetailVoiceAndGranularConnectors() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "fleet_update_check" -> true to JSONObject().put(
                    "fleetUpdateCheck",
                    JSONObject().put(
                        "appAndServers",
                        JSONArray().put(
                            JSONObject()
                                .put("id", "env-hub-1")
                                .put("isLocal", true)
                                .put("currentVersion", "2.4.1-nightly")
                                .put("availableVersion", "2.5.0")
                                .put("updateAvailable", true)
                                .put("platform", "macos"),
                        ),
                    ),
                ).toString()
                else -> true to "{}"
            }
        }
        val httpCalls = mutableListOf<RecordedHttp>()
        val (client, socketId) = attachLiveClient(bridge, dispatcher) { method, path, body ->
            httpCalls.add(RecordedHttp(method, path, body))
            when {
                method == "GET" && path == "/api/speech/catalog" -> 200 to JSONObject()
                    .put(
                        "models",
                        JSONArray().put(
                            JSONObject()
                                .put("id", "whisper-small")
                                .put("name", "Whisper Small")
                                .put("description", "Fast multilingual")
                                .put("sizeBytes", 500_000_000L)
                                .put("installed", true)
                                .put("selected", false),
                        ),
                    )
                    .toString()
                method == "POST" && path == "/api/speech/models/select" -> 200 to JSONObject().put("ok", true).toString()
                method == "POST" && path == "/api/connectors/bot-scope" -> 200 to JSONObject().put("ok", true).toString()
                else -> 404 to "{}"
            }
        }
        seedStandardHostFrames(bridge, socketId = socketId)
        val service = client.settingsSuite

        // S10-10: full loadEnvironmentDetail + checkEnvironmentUpdate sends hosts: ["local"]
        val avail = service.checkEnvironmentUpdate("env-hub-1")
        assertTrue(avail is M4CResult.Success)
        assertEquals("2.5.0", (avail as M4CResult.Success).value)
        val checkRpc = bridge.sentRpcs.last { it.method == "fleet_update_check" }
        val hostsArr = JSONObject(checkRpc.paramsJson).optJSONArray("hosts")
        assertNotNull("fleet_update_check must send hosts=[\"local\"] for phone policy", hostsArr)
        assertEquals("local", hostsArr!!.getString(0))

        val detail = (service.loadEnvironmentDetail("env-hub-1") as M4CResult.Success).value!!
        assertEquals("2.4.1-nightly", detail.serverVersion)
        assertTrue(detail.memoryReachable)
        assertEquals(5, detail.worktreeCleanup.worktreeKeepRecent)
        assertEquals(21, detail.worktreeCleanup.worktreeAfterDays)
        assertFalse(detail.worktreeCleanup.worktreeOnArchive)
        assertNotNull(detail.currentHub)
        assertTrue(detail.providers.any { it.instanceId == "claude" })

        // S10-11: voice models
        val voiceLoaded = service.loadVoiceModels("env-hub-1")
        assertTrue("loadVoiceModels should hydrate from /api/speech/catalog: $voiceLoaded", voiceLoaded is M4CResult.Success)
        val voiceEnv = (voiceLoaded as M4CResult.Success).value.voiceModelsByEnvironment["env-hub-1"]
        assertNotNull(voiceEnv)
        assertEquals("whisper-small", voiceEnv!!.models.first().id)

        val voiceSelected = service.selectVoiceModel("env-hub-1", "whisper-small")
        assertTrue(voiceSelected is M4CResult.Success)
        assertTrue(httpCalls.any { it.method == "POST" && it.path == "/api/speech/models/select" })

        // S10-12: granular connector access
        val connRes = service.apply(SettingsMutation.SetConnectorAccess("google-workspace", SettingsConnectorAccess.READ))
        assertTrue(connRes is M4CResult.Success)
        val scopePost = httpCalls.last { it.path == "/api/connectors/bot-scope" }
        val scopeJson = JSONObject(scopePost.body!!)
        assertEquals("goat", scopeJson.getString("botId"))
        assertEquals("google-workspace", scopeJson.getString("connectorId"))
        assertEquals("read_only", scopeJson.getString("access"))

        // S10-09: Diagnostics thread streams registry populated from live workspace threads
        assertTrue("Diagnostics thread streams registry should have recorded lines", SettingsThreadStreamDiagnosticsRegistry.lines().isNotEmpty())

        // S10-07: SettingsLanguageBinding wraps locale context for pre-API-33 per-app Korean locale
        val wrappedKo = AndroidSettingsAppLocaleStore.wrapLocaleContext(RuntimeEnvironment.getApplication(), "ko")
        assertEquals("ko", wrappedKo.resources.configuration.locales[0].language)
        assertEquals("설정", wrappedKo.getString(R.string.settings_suite_title))
        assertEquals("결정 받은함", wrappedKo.getString(R.string.review_decisions_title))
    }

    @Test
    fun s10_06_koreanI18nCompletenessAnd378KeyParity() {
        val resDir = listOf(
            File("src/main/res"),
            File("app/src/main/res"),
            File("apps/mobile-android/app/src/main/res"),
        ).first { it.isDirectory }

        fun parseMap(file: File): Map<String, String> {
            assertTrue("Missing XML file: ${file.path}", file.isFile)
            val factory = DocumentBuilderFactory.newInstance().apply {
                setFeature(XMLConstants.FEATURE_SECURE_PROCESSING, true)
                setFeature("http://apache.org/xml/features/disallow-doctype-decl", true)
            }
            val doc = factory.newDocumentBuilder().parse(file)
            val nodes = doc.documentElement.getElementsByTagName("string")
            val out = LinkedHashMap<String, String>()
            for (i in 0 until nodes.length) {
                val el = nodes.item(i) as Element
                out[el.getAttribute("name")] = el.textContent
            }
            return out
        }

        // 1. 5 previously missing values-ko/ XML files now exist and match values/ key-for-key
        val fiveFiles = listOf(
            "widget_strings.xml",
            "strings_w11f_board_en_only.xml",
            "strings_w11f_mount_en_only.xml",
            "strings_w11f_remote_en_only.xml",
            "strings_w11f_voice_find_en_only.xml",
        )
        for (fileName in fiveFiles) {
            val en = parseMap(File(resDir, "values/$fileName"))
            val ko = parseMap(File(resDir, "values-ko/$fileName"))
            assertEquals("Key parity mismatch in values-ko/$fileName", en.keys, ko.keys)
        }

        // 2. 21 bot_profile_* keys live in values-ko/strings_android_native.xml (and values-ko/bots_profile.xml matches values/bots_profile.xml)
        val enNative = parseMap(File(resDir, "values/strings_android_native.xml"))
        val koNative = parseMap(File(resDir, "values-ko/strings_android_native.xml"))
        assertEquals("values-ko/strings_android_native.xml key parity", enNative.keys, koNative.keys)
        assertEquals(21, koNative.keys.count { it.startsWith("bot_profile_") })

        val enBotsProfile = parseMap(File(resDir, "values/bots_profile.xml"))
        val koBotsProfile = parseMap(File(resDir, "values-ko/bots_profile.xml"))
        assertEquals("values-ko/bots_profile.xml key parity", enBotsProfile.keys, koBotsProfile.keys)

        // 3. values/strings.xml keeps 378-key 1:1 parity, and all 5 adaptive_copy_* keys are translated in values-ko/strings.xml
        val enStrings = parseMap(File(resDir, "values/strings.xml"))
        val koStrings = parseMap(File(resDir, "values-ko/strings.xml"))
        assertEquals(378, enStrings.size)
        assertEquals(enStrings.keys, koStrings.keys)
        for (key in listOf(
            "adaptive_copy_pr_failure",
            "adaptive_copy_pr_success",
            "adaptive_copy_thread_failure",
            "adaptive_copy_thread_success",
            "adaptive_copy_try_again",
        )) {
            assertNotEquals("values-ko/strings.xml '$key' must be translated", enStrings[key], koStrings[key])
        }

        // 4. All previously untranslated English-identical UI entries in values-ko/ are now translated
        val checkedFiles = listOf(
            "inbox_queue.xml",
            "strings_a8_composer.xml",
            "strings_a8_git.xml",
            "strings_a8_media.xml",
            "strings_a8_notes.xml",
        )
        val allowedTechnicalIdentical = setOf(
            "a8_composer_size_kb",
            "a8_composer_size_mb",
            "a8_git_placeholder_base_branch",
            "a8_git_term_mr_short",
            "a8_git_term_pr_short",
            "a8_git_status_pr_state",
            "a8_media_count_times",
            "a8_media_route_short_api",
            "a8_media_route_short_cli",
            "a8_notes_path_placeholder",
        )
        val remainingUntranslated = mutableListOf<String>()
        for (fileName in checkedFiles) {
            val en = parseMap(File(resDir, "values/$fileName"))
            val ko = parseMap(File(resDir, "values-ko/$fileName"))
            assertEquals("Key parity in $fileName", en.keys, ko.keys)
            for ((k, enVal) in en) {
                if (k in allowedTechnicalIdentical) continue
                if (ko[k] == enVal) remainingUntranslated.add("$fileName:$k")
            }
        }
        assertTrue(
            "Untranslated English-identical entries remain in values-ko/: $remainingUntranslated",
            remainingUntranslated.isEmpty(),
        )

        // 5. Settings & reviewdecisions Korean XML catalogs exist and resolve in Korean locale
        val enSettings = parseMap(File(resDir, "values/strings_settings_suite.xml"))
        val koSettings = parseMap(File(resDir, "values-ko/strings_settings_suite.xml"))
        assertEquals(enSettings.keys, koSettings.keys)
        assertTrue(koSettings.size >= 40)

        val baseCtx: Context = RuntimeEnvironment.getApplication()
        val koConfig = Configuration(baseCtx.resources.configuration).apply { setLocale(Locale.KOREAN) }
        val koCtx = baseCtx.createConfigurationContext(koConfig)
        val koHubTitle = koCtx.getString(R.string.settings_title)
        assertTrue("Expected Korean settings title, got '$koHubTitle'", koHubTitle.any { it in '\uAC00'..'\uD7A3' })
    }

    @Test
    fun r1_p0_1_p2_1_p2_2_accountDelete503ProbeStatusDeletingAndSessionNoticeReset() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { _ -> true to "{}" }
        var statusMode = "error"
        var pendingRevokes = true
        val (client, socketId) = attachLiveClient(bridge, dispatcher) { method, path, _ ->
            when {
                method == "GET" && path == "/api/account/status" -> when (statusMode) {
                    "error" -> 503 to JSONObject().put("error", "Host offline").toString()
                    "deleting" -> 200 to JSONObject()
                        .put("status", "deleting")
                        .put("authenticated", true)
                        .put("meshBound", true)
                        .put("pendingDeletionEmail", "avery@example.com")
                        .toString()
                    else -> 200 to JSONObject()
                        .put("status", "signed_in")
                        .put("authenticated", true)
                        .put("meshBound", true)
                        .put("account", JSONObject().put("accountId", "acct_1").put("email", "avery@example.com"))
                        .toString()
                }
                method == "GET" && path == "/api/account/web-sessions" -> 200 to JSONObject()
                    .put("sessions", JSONArray())
                    .put("pendingRevokeAll", pendingRevokes)
                    .toString()
                method == "POST" && path == "/api/account/delete" -> {
                    statusMode = "deleting"
                    // Simulate production LiveViewHostRpc discarding the non-2xx JSON body
                    503 to JSONObject().put("deletionPending", true).toString()
                }
                else -> 404 to "{}"
            }
        }
        seedStandardHostFrames(bridge, socketId = socketId)
        val service = client.settingsSuite

        // P2-2: Before /api/account/status succeeds, statusLoaded must be false (never fake "Not signed in")
        val initial = (service.loadSnapshot() as M4CResult.Success).value
        assertFalse("P2-2: failed /api/account/status must not report statusLoaded=true", initial.account.statusLoaded)
        assertNotNull("P2-2: statusError should be set on load failure", initial.account.statusError)
        assertTrue("pendingRevokeAll=true sets notice", initial.webSessionsPendingRevokeNotice)

        // P2-1: Next refresh with pendingRevokeAll=false must clear webSessionsPendingRevokeNotice
        statusMode = "signed_in"
        pendingRevokes = false
        val refreshed = (service.loadSnapshot() as M4CResult.Success).value
        assertTrue(refreshed.account.statusLoaded)
        assertTrue(refreshed.account.signedIn)
        assertFalse("P2-1: pendingWebSessionRevokeNotice must clear when host reports none", refreshed.webSessionsPendingRevokeNotice)

        // P0-1: Production 503 on POST /api/account/delete (body discarded by LiveViewHostRpc) recovers via GET /api/account/status
        val delRes = service.deleteAccount("avery@example.com", "DELETE ACCOUNT")
        assertTrue("P0-1: 503 with host status='deleting' must enter deletionPending state: $delRes", delRes is M4CResult.Success)
        val delAccount = (delRes as M4CResult.Success).value.account
        assertTrue("P0-1: status='deleting' must set deletionPending=true", delAccount.deletionPending)
        assertFalse("P0-1: deletionPending=true must force signedIn=false", delAccount.signedIn)
        assertEquals("avery@example.com", delAccount.pendingDeletionEmail)
    }

    @Test
    fun r1_p0_2_performScopedRpc_injectsMachineOnlyForAllowedClosedFrameAllowlist() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { _ -> true to "{}" }
        val (client, socketId) = attachLiveClient(bridge, dispatcher)
        seedStandardHostFrames(bridge, socketId = socketId)
        val service = client.settingsSuite

        try {
            LiveSettingsSuiteRuntimeBindings.updateScope(SettingsScope(selectedEnvironmentIds = setOf("node-linux-2")))
            bridge.sentRpcs.clear()

            service.loadSnapshot()
            service.apply(SettingsMutation.Toggle(SettingsControlIds.KEYBOARD_PROMPT_SUGGESTIONS, true))
            service.apply(SettingsMutation.Act(SettingsControlIds.APPEARANCE_AGENT_RESET))
            service.apply(SettingsMutation.Act(SettingsControlIds.GOAT_BOT_HOME_PREFIX + "node-linux-2"))
            service.apply(SettingsMutation.RunConfirmed(SettingsConfirmation.RemoveProject("goat")))
            service.checkEnvironmentUpdate("node-linux-2")

            // Routable RPCs MUST include machine
            val updateSettings = bridge.sentRpcs.last { it.method == "update_settings" }
            assertNotNull("update_settings must include machine", JSONObject(updateSettings.paramsJson).optJSONObject("machine"))
            // S1-P1-15 (phone_policy.rs:155-177): Memory* { machine: Some(_) } is strictly LocalUiOnly,
            // so loadSnapshot() must never send relayed memory_list_files for a remote peer.
            assertTrue(
                "memory_list_files must NOT be sent relayed for a remote peer (LocalUiOnly)",
                bridge.sentRpcs.none { it.method == "memory_list_files" },
            )

            // Closed frames MUST NOT include machine
            for (closedMethod in listOf(
                "list_scheduled_tasks",
                "update_appearance",
                "pool_primary_set",
                "delete_project",
                "fleet_update_check",
            )) {
                val rpc = bridge.sentRpcs.firstOrNull { it.method == closedMethod }
                assertNotNull("Expected $closedMethod to be sent", rpc)
                assertFalse(
                    "P0-2: closed frame $closedMethod must NOT include machine, got ${rpc!!.paramsJson}",
                    JSONObject(rpc.paramsJson).has("machine"),
                )
            }
        } finally {
            LiveSettingsSuiteRuntimeBindings.updateScope(SettingsScope())
        }
    }

    @Test
    fun r1_p0_3_p2_4_connectorsCanonicalSchemaApprovalHashAndFallbackMcp() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { _ -> true to "{}" }
        val httpCalls = mutableListOf<RecordedHttp>()
        var failApproval = true
        val (client, socketId) = attachLiveClient(bridge, dispatcher) { method, path, body ->
            httpCalls.add(RecordedHttp(method, path, body))
            when {
                method == "GET" && path == "/api/connectors/snapshot" -> 200 to JSONObject()
                    .put(
                        "connectors",
                        JSONArray().put(
                            JSONObject()
                                .put("id", "github-mcp")
                                .put("displayName", "GitHub MCP")
                                .put("onboardingState", "needs_auth")
                                .put("enabled", true)
                                .put("spec", JSONObject().put("tierKind", "mcp").put("oauth_supported", true)),
                        ),
                    )
                    .put(
                        "pendingApprovals",
                        JSONArray().put(
                            JSONObject()
                                .put("kind", "install_preview")
                                .put("approvalId", "apr-99")
                                .put("approvalHash", "sha256-deadbeef")
                                .put("connectorId", "github-mcp")
                                .put("displayName", "GitHub MCP")
                                .put("readTools", JSONArray().put("list_prs").put("get_pr"))
                                .put("writeTools", JSONArray().put("create_issue"))
                                .put("origin", JSONObject().put("botName", "GOAT Bot").put("role", "main")),
                        ),
                    )
                    .toString()
                method == "POST" && path == "/api/connectors/approvals/approve" ->
                    if (failApproval) 400 to JSONObject().put("error", "Hash mismatch").toString()
                    else 200 to JSONObject().put("ok", true).toString()
                method == "POST" && path == "/api/connectors/bot-scope" -> 404 to "{}"
                else -> 404 to "{}"
            }
        }
        seedStandardHostFrames(bridge, socketId = socketId)
        val service = client.settingsSuite

        val snap = (service.loadSnapshot() as M4CResult.Success).value
        val conn = snap.connectors.first { it.id == "github-mcp" }
        assertEquals("GitHub MCP", conn.name)
        assertEquals(SettingsConnectorStatus.NEEDS_SIGN_IN, conn.status)
        assertTrue("spec.oauth_supported must map to oauthSupported=true", conn.oauthSupported)

        assertEquals("P0-3: pendingApprovals must not be dropped", 1, snap.connectorApprovals.size)
        val appr = snap.connectorApprovals.first()
        assertEquals("apr-99", appr.id)
        assertEquals("sha256-deadbeef", appr.approvalHash)
        assertEquals("GitHub MCP", appr.name)
        assertEquals(2, appr.readToolCount)
        assertEquals(1, appr.writeToolCount)
        assertEquals("GOAT Bot", appr.originBotName)

        // Failed approval must return Failure and NOT remove approval from cache
        val failed = service.apply(SettingsMutation.Act("connector.approve.apr-99"))
        assertTrue("Failed approval HTTP must propagate Failure: $failed", failed is M4CResult.Failure)
        val approveBody = JSONObject(httpCalls.last { it.path == "/api/connectors/approvals/approve" }.body!!)
        assertEquals("apr-99", approveBody.getString("approvalId"))
        assertEquals("sha256-deadbeef", approveBody.getString("approvalHash"))
        assertTrue(approveBody.getBoolean("approve"))
        assertFalse("Must use canonical 'approve', not 'approved'", approveBody.has("approved"))

        // Succeeding approval removes it cleanly
        failApproval = false
        val ok = service.apply(SettingsMutation.Act("connector.approve.apr-99"))
        assertTrue("Succeeding approval must return Success: $ok", ok is M4CResult.Success)

        // P0-21/P0-22: When /api/connectors/bot-scope returns 404, must NOT fall back to LocalUiOnly patch_mcp_server
        bridge.sentRpcs.clear()
        val scope404 = service.apply(SettingsMutation.SetConnectorAccess("github-mcp", SettingsConnectorAccess.READ))
        assertTrue("404 on /api/connectors/bot-scope must fail cleanly without patch_mcp_server fallback", scope404 is M4CResult.Failure)
        assertFalse("LocalUiOnly patch_mcp_server must NEVER be sent over Pen", bridge.sentRpcs.any { it.method == "patch_mcp_server" })
    }

    @Test
    fun r1_p1_1_p1_2_p1_3_botFastRoutingClearSessionCacheIntegrityAndChannelContract() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        var failNextUpdate = false
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "list_bots" -> true to JSONObject().put(
                    "bots",
                    JSONArray().put(
                        JSONObject()
                            .put("botId", "goat")
                            .put("sessionThreadId", "thr-goat-main")
                            .put("fastRouting", JSONObject().put("enabled", false))
                            .put(
                                "approvedFallbacks",
                                JSONArray().put(
                                    JSONObject().put(
                                        "selection",
                                        JSONObject().put("instanceId", "codex").put("model", "gpt-5"),
                                    ),
                                ),
                            ),
                    ),
                ).toString()
                "bot_channel" -> true to JSONObject().put(
                    "botChannel",
                    JSONObject().put(
                        "connections",
                        JSONArray().put(
                            JSONObject()
                                .put("connectionId", "conn-slack-42")
                                .put("platform", "slack")
                                .put("status", "connected")
                                .put("displayName", "Acme Corp"),
                        ),
                    ),
                ).toString()
                "update_bot" ->
                    if (failNextUpdate) false to "rejected by host"
                    else true to JSONObject().put(
                        "bot",
                        JSONObject()
                            .put("botId", "goat")
                            .put("sessionThreadId", "thr-goat-main")
                            .put("fastRouting", JSONObject().put("enabled", true))
                            .put(
                                "approvedFallbacks",
                                JSONArray().put(
                                    JSONObject().put(
                                        "selection",
                                        JSONObject().put("instanceId", "codex").put("model", "gpt-5"),
                                    ),
                                ),
                            ),
                    ).toString()
                "update_settings", "pool_primary_set" ->
                    if (failNextUpdate) false to "rejected by host" else true to "{}"
                else -> true to "{}"
            }
        }
        val (client, socketId) = attachLiveClient(bridge, dispatcher)
        seedStandardHostFrames(bridge, socketId = socketId)
        val service = client.settingsSuite

        // P0-22 / P1-3: local paired host never sends LocalUiOnly local list_bots; canonical connectionId/displayName parsed
        val snap0 = (service.loadSnapshot() as M4CResult.Success).value
        assertFalse("Local paired host must never send LocalUiOnly list_bots", bridge.sentRpcs.any { it.method == "list_bots" })
        assertEquals("conn-slack-42", snap0.channels.first().connectionId)
        assertEquals("Acme Corp", snap0.channels.first().workspaceLabel)

        // P1-2: update_bot response hydrates approvedFallbacks without local list_bots
        service.apply(SettingsMutation.AddBackupModel("codex:gpt-5", "gpt-5", "codex"))
        val snapAfterAdd = (service.loadSnapshot() as M4CResult.Success).value
        assertEquals(1, snapAfterAdd.goatBot.backupModels.size)
        assertEquals("gpt-5", snapAfterAdd.goatBot.backupModels.first().model)

        // P1-1: fastRouting must be { "enabled": bool }, and reset session must call clear_session with threadId
        bridge.sentRpcs.clear()
        service.apply(SettingsMutation.Toggle(SettingsControlIds.GOAT_BOT_SESSION_ROUTING, false))
        val fastRpc = bridge.sentRpcs.last { it.method == "update_bot" }
        val fastRoutingObj = JSONObject(fastRpc.paramsJson).optJSONObject("fastRouting")
        assertNotNull("P1-1: update_bot.fastRouting must be a JSONObject {enabled}", fastRoutingObj)
        assertTrue(fastRoutingObj!!.getBoolean("enabled"))

        service.apply(SettingsMutation.Act(SettingsControlIds.GOAT_BOT_RESET_SESSION_PREFIX + "goat"))
        assertFalse("reset_bot_session must never be sent", bridge.sentRpcs.any { it.method == "reset_bot_session" })
        val clearRpc = bridge.sentRpcs.last { it.method == "clear_session" }
        assertEquals("thr-goat-main", JSONObject(clearRpc.paramsJson).getString("threadId"))

        // P1-2: Failed RPCs must NOT mutate cached host toggles, backup models, or chosenHomeEnvId
        failNextUpdate = true
        val failedToggle = service.apply(SettingsMutation.Toggle(SettingsControlIds.KEYBOARD_PROMPT_SUGGESTIONS, true))
        assertTrue(failedToggle is M4CResult.Failure)
        val failedBackup = service.apply(SettingsMutation.AddBackupModel("claude:claude-sonnet-4", "claude-sonnet-4", "claude"))
        assertTrue(failedBackup is M4CResult.Failure)
        val failedHome = service.apply(SettingsMutation.Act(SettingsControlIds.GOAT_BOT_HOME_PREFIX + "node-linux-2"))
        assertTrue(failedHome is M4CResult.Failure)

        failNextUpdate = false
        val afterFail = (service.loadSnapshot() as M4CResult.Success).value
        assertFalse("Failed update_settings must not flip promptSuggestions", afterFail.keyboard.promptSuggestions)
        assertEquals("Failed update_bot must not mutate backupModels", 1, afterFail.goatBot.backupModels.size)
        assertEquals("env-hub-1", afterFail.goatBot.homeEnvironmentId)

        // P1-2: Confirmed host toggle is overridden when desktop pushes a newer HostFrame::Settings
        service.apply(SettingsMutation.Toggle(SettingsControlIds.KEYBOARD_PROMPT_SUGGESTIONS, true))
        assertTrue((service.loadSnapshot() as M4CResult.Success).value.keyboard.promptSuggestions)
        bridge.emitInboundFrame(
            "env-hub-1",
            socketId,
            JSONObject()
                .put("type", "settings")
                .put("settings", JSONObject().put("promptSuggestions", false))
                .toString(),
        )
        assertFalse(
            "New HostFrame::Settings must supersede prior confirmed toggle without shadowing",
            (service.loadSnapshot() as M4CResult.Success).value.keyboard.promptSuggestions,
        )
    }

    @Test
    fun r1_p1_4_p1_5_webhookScheduleSerializationAndLegacyLocaleListenerCleanup() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val webhookScheduleWire = JSONObject()
            .put("type", "webhook")
            .put("signature", JSONObject().put("header", "X-Hub-Signature-256").put("encoding", "hex").put("prefix", "sha256="))
            .put("maxDeliveryAgeMinutes", 15)
            .put("dedupe", JSONObject().put("replayKey", "delivery_id").put("coalesceKey", "pr.number").put("coalesceWindowSeconds", 60))
            .put(
                "filters",
                JSONArray()
                    .put(JSONObject().put("path", "action").put("op", "in").put("value", JSONArray().put("opened").put("reopened")))
                    .put(JSONObject().put("path", "pull_request.id").put("op", "exists")),
            )
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "list_scheduled_tasks" -> true to JSONObject().put(
                    "scheduledTasks",
                    JSONArray().put(
                        JSONObject()
                            .put("scheduledTaskId", "st-wh-1")
                            .put("title", "PR Webhook")
                            .put("prompt", "Review PR")
                            .put("enabled", true)
                            .put("schedule", webhookScheduleWire),
                    ),
                ).toString()
                "update_scheduled_task" -> true to JSONObject().put(
                    "scheduledTask",
                    JSONObject()
                        .put("scheduledTaskId", "st-wh-1")
                        .put("title", "PR Webhook")
                        .put("prompt", "Review PR")
                        .put("enabled", true)
                        .put("schedule", webhookScheduleWire),
                ).toString()
                else -> true to "{}"
            }
        }
        val (client, socketId) = attachLiveClient(bridge, dispatcher)
        seedStandardHostFrames(bridge, socketId = socketId)
        val service = client.settingsSuite

        // P1-4 parseSchedule: "in" filter reads canonical "value" JSON array
        val catalog = (service.loadScheduledTaskEditorData() as M4CResult.Success).value
        val wh = catalog.tasks.first { it.id == "st-wh-1" }.schedule as ScheduledTaskSchedule.Webhook
        assertEquals("X-Hub-Signature-256", wh.signature?.header)
        assertEquals(15, wh.maxDeliveryAgeMinutes)
        assertEquals("delivery_id", wh.replayKey)
        assertEquals("pr.number", wh.coalesceKey)
        assertEquals(60, wh.coalesceWindowSeconds)
        val inFilter = wh.filters?.first { it.path == "action" } as WebhookFilterValue.InList
        assertEquals(listOf("opened", "reopened"), inFilter.values)

        // P0-22: update_scheduled_task via upsertScheduledTask omits projectId, boundThreadId, and webhook schedule (closed frame + phone_policy_routines)
        bridge.sentRpcs.clear()
        val upsert = service.upsertScheduledTask(
            "env-hub-1",
            ScheduledTaskUpsertRequest(
                id = "st-wh-1",
                requireExisting = true,
                title = "PR Webhook",
                prompt = "Review PR",
                enabled = true,
                projectId = "proj-goat",
                modelSelection = ScheduledTaskModelSelection("claude", "claude-opus-4"),
                workspaceStrategy = ScheduledTaskWorkspaceStrategy.Root,
                runtimeMode = ScheduledTaskRuntimeMode.FULL_ACCESS,
                schedule = ScheduledTaskSchedule.Webhook(
                    signature = WebhookSignatureConfig("X-Hub-Signature-256", "hex", "sha256="),
                    maxDeliveryAgeMinutes = 15,
                    replayKey = "delivery_id",
                    coalesceKey = "pr.number",
                    coalesceWindowSeconds = 60,
                    filters = listOf(
                        WebhookFilterValue.InList("action", listOf("opened", "reopened")),
                        WebhookFilterValue.Text("repo", WebhookFilterOp.EQUALS, "goat"),
                        WebhookFilterValue.Exists("pull_request.id"),
                    ),
                ),
            ),
        )
        assertTrue("upsertScheduledTask failed: $upsert", upsert is M4CResult.Success)
        val sentUpdate = JSONObject(bridge.sentRpcs.last { it.method == "update_scheduled_task" }.paramsJson)
        assertEquals("st-wh-1", sentUpdate.getString("scheduledTaskId"))
        assertFalse("closed_update_scheduled_task forbids projectId", sentUpdate.has("projectId"))
        assertFalse("phone_policy_routines forbids boundThreadId on update", sentUpdate.has("boundThreadId"))
        assertFalse("phone_policy_routines forbids webhook schedule on update", sentUpdate.has("schedule"))

        // P1-5: Legacy locale listener can be replaced and cleared without retaining an Activity
        val appContext = RuntimeEnvironment.getApplication()
        val store = AndroidSettingsAppLocaleStore(context = appContext, sdkInt = 31)
        var calls = 0
        store.setLegacyLocaleChangedListener { calls++ }
        store.setLocale(SettingsLocale.KO)
        assertEquals(1, calls)
        store.setLegacyLocaleChangedListener(null)
        store.setLocale(SettingsLocale.EN)
        assertEquals("Cleared listener must not fire after detach", 1, calls)
    }
}
