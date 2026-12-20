package si.goat.mobile.features.settings

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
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
import si.goat.mobile.features.settings.diagnostics.SettingsCrashLogSnapshot
import si.goat.mobile.features.settings.diagnostics.SettingsCrashRecord
import si.goat.mobile.features.settings.diagnostics.SettingsDiagnosticsCopy
import si.goat.mobile.features.settings.diagnostics.SettingsDiagnosticsViewModel
import si.goat.mobile.features.settings.notifications.SettingsAgentAlertScope
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation
import java.util.concurrent.ConcurrentHashMap

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class WaveArchAndroidMig05Test {

    @After
    fun tearDown() {
        RustPreferencesStoreAdapter.resetForTests()
        RustWave2SettingsAdapter.resetForTests()
    }

    @Test
    fun preferencesStoreAdapterDefaultsPatchRoundTripAndReset() {
        val store = RustPreferencesStoreAdapter.open()
        val initial = store.snapshot()
        assertEquals(RustThemePreference.SYSTEM, initial.theme)
        assertEquals(RustAgentVisibilityScope.OWNED_AGENTS_ONLY, initial.agentVisibility)
        assertEquals(RustNotificationPrivacyMode.SAFE_GENERIC, initial.notificationPrivacy)
        assertFalse(initial.compactDensity)
        assertTrue(initial.hapticsEnabled)
        assertNull(initial.activeMachineId)
        assertTrue(initial.liveActivitiesEnabled)
        assertTrue(initial.syncHostTheme)
        assertEquals("system", initial.locale)
        assertEquals(0L, store.revision())

        val patched = store.applyPatchJson(
            """{"theme":"dark","agentVisibility":"all_workspace_agents","notificationPrivacy":"full_preview","activeMachineId":"mac-studio-1","syncHostTheme":false,"locale":"ko-KR"}""",
        )
        assertEquals(RustThemePreference.DARK, patched.theme)
        assertEquals(RustAgentVisibilityScope.ALL_WORKSPACE_AGENTS, patched.agentVisibility)
        assertEquals(RustNotificationPrivacyMode.FULL_PREVIEW, patched.notificationPrivacy)
        assertEquals("mac-studio-1", patched.activeMachineId)
        assertFalse(patched.syncHostTheme)
        assertEquals("ko-KR", patched.locale)
        assertEquals(1L, store.revision())

        val serialized = store.toJson()
        val restored = RustPreferencesStoreAdapter.open(serialized)
        assertEquals(patched, restored.snapshot())

        // Clearing activeMachineId explicitly with null works and increments revision.
        val cleared = store.applyPatchJson("""{"activeMachineId":null}""")
        assertNull(cleared.activeMachineId)
        assertEquals(2L, store.revision())

        val reset = store.resetDefaults()
        assertEquals(initial, reset)
        assertEquals(3L, store.revision())
    }

    @Test
    fun preferencesStoreAdapterRejectsInvalidPatchesAtomically() {
        val store = RustPreferencesStoreAdapter.open()
        store.applyPatchJson("""{"theme":"light","locale":"ko"}""")
        val revBefore = store.revision()
        val snapBefore = store.snapshot()

        val invalidPatches = listOf(
            """{"unknownKey":true}""",
            """{"syncHostTheme":false,"sync_host_theme":true}""",
            """{"activeMachineId":"bad\nid"}""",
            """{"activeMachineId":"${"a".repeat(129)}"}""",
            """{"locale":"bad locale with spaces"}""",
            """{"theme":"neon"}""",
            """[1,2,3]""",
            """{"theme":""",
        )
        for (bad in invalidPatches) {
            try {
                store.applyPatchJson(bad)
                fail("Expected IllegalArgumentException for invalid patch: $bad")
            } catch (_: IllegalArgumentException) {
                // Expected fail-closed rejection
            }
            assertEquals("Revision mutated after failed patch $bad", revBefore, store.revision())
            assertEquals("Snapshot mutated after failed patch $bad", snapBefore, store.snapshot())
        }
    }

    @Test
    fun settingsSuiteStoreAdapterHydratesMergesNotificationsAndBuildsAll18Frames() {
        val store = RustWave2SettingsAdapter.openSettingsStore()
        assertEquals(1, store.schemaVersion())
        assertEquals(0L, store.revision("env-1"))

        val seeded = store.mergeNotificationPreferencesJson(
            "env-1",
            JSONObject()
                .put("agentScope", "owned_agents_only")
                .put("phoneOnlyWhenAway", true)
                .put("awayAfterSecs", 90)
                .put("customSibling", "preserved")
                .toString(),
        )
        assertEquals(1, seeded.schemaVersion)
        assertEquals(1L, seeded.revision)

        val patched = store.mergeNotificationPreferencesJson(
            "env-1",
            """{"phoneOnlyWhenAway":false}""",
        )
        val parsed = JSONObject(patched.payloadJson)
        val data = parsed.getJSONObject("data")
        assertFalse(data.getBoolean("phoneOnlyWhenAway"))
        assertEquals("owned_agents_only", data.getString("agentScope"))
        assertEquals(90, data.getInt("awayAfterSecs"))
        assertEquals("preserved", data.getString("customSibling"))
        assertEquals(2L, patched.revision)

        // Bounds validation matches Rust SettingsSuiteStore (awayAfterSecs 5..=3600, heldEscalationSecs 0..=300).
        for (bad in listOf("""{"awayAfterSecs":4}""", """{"awayAfterSecs":3601}""", """{"heldEscalationSecs":301}""")) {
            try {
                store.mergeNotificationPreferencesJson("env-1", bad)
                fail("Expected validation failure for $bad")
            } catch (_: IllegalArgumentException) {
                // expected
            }
        }
        assertEquals(2L, store.revision("env-1"))

        val skills = store.hydrateSectionJson(
            "env-1",
            RustSettingsSection.SKILLS,
            """{"globalSkills":{"globalSkillsDir":"/home/dev/.agents/skills","skills":[{"name":"goat-discipline"}]}}""",
        )
        assertEquals(3L, skills.revision)
        val envSnap = JSONObject(store.snapshotEnvironmentJson("env-1").payloadJson)
        assertEquals(1, envSnap.getInt("schemaVersion"))
        assertEquals("preserved", envSnap.getJSONObject("notifications").getString("customSibling"))

        val m = RustSettingsMachineRef(nodeId = "mac-studio-1", name = "Mac Studio")
        val frames = listOf(
            store.buildRotateWebhookToken("r1", "c1", "sched_1") to "rotate_webhook_token",
            store.buildListWebhookDeliveries("r2", "c2", "sched_1", null) to "list_webhook_deliveries",
            store.buildReplayWebhookDelivery("r3", "c3", "sched_1", "whdel-1") to "replay_webhook_delivery",
            store.buildTestWebhookTask("r4", "c4", "sched_1", "{}") to "test_webhook_task",
            store.buildListAppEventCatalog("r5", "c5") to "list_app_event_catalog",
            store.buildListAppEventAttempts("r6", "c6", "sched_1") to "list_app_event_attempts",
            store.buildTestAppEventTask("r7", "c7", "sched_1", "alert") to "test_app_event_task",
            store.buildListComputerUseApps("r8", "c8", "t1", m) to "list_computer_use_apps",
            store.buildResumeComputerUse("r9", "c9", m) to "resume_computer_use",
            store.buildStopComputerUse("r10", "c10", "Stopped", m) to "stop_computer_use",
            store.buildRevokeComputerUseApp("r11", "c11", "t1", "Notes", m) to "revoke_computer_use_app",
            store.buildComputerUsePermissions("r12", "c12", m) to "computer_use_permissions",
            store.buildRescanGlobalSkills("r13", "c13", "t1", m, "/tmp/ws", true) to "rescan_global_skills",
            store.buildListBotNotes("r14", "c14", "bot-1") to "list_bot_notes",
            store.buildWriteBotNotes("r15", "c15", "bot-1", "hello", "rev-1") to "write_bot_notes",
            store.buildFleetUpdateCheck("r16", "c16", true, true, listOf("local")) to "fleet_update_check",
            store.buildReadAppearance("r17", "c17") to "read_appearance",
            store.buildProactiveActionJson("r18", "c18", """{"action":"get_status"}""") to "proactive_action",
        )
        for ((env, expectedType) in frames) {
            assertEquals(1, env.schemaVersion)
            assertEquals(expectedType, env.frameType)
            val wire = JSONObject(env.frameJson)
            assertEquals(expectedType, wire.getString("type"))
            assertEquals(env.reqId, wire.getString("reqId"))
            assertEquals(env.clientRequestId, wire.getString("clientRequestId"))
            assertTrue("Frame envelope toString must redact frameJson", env.toString().contains("[REDACTED"))
        }

        assertEquals(listOf("env-1"), store.listEnvironments())
        assertTrue(store.removeEnvironment("env-1"))
        assertTrue(store.listEnvironments().isEmpty())
    }

    @Test
    fun diagnosticsRedactorScrubsTextJsonAndViewModelExports() = runTest(UnconfinedTestDispatcher()) {
        val syntheticJwt = listOf("eyJ", "hbGciOiJub25lIn0", ".", "eyJ", "zdWIiOiJ0ZXN0In0", ".", "c2lnbmF0dXJlMTIz").joinToString("")
        val bearerLine = "Authorization: Bearer $syntheticJwt on https://host.example/pair?access_token=abc99887766&ok=1 (HTTP 404)"
        val scrubbedText = RustWave2SettingsAdapter.redactDiagnosticsText(bearerLine)
        assertTrue(scrubbedText.contains("[REDACTED]"))
        assertFalse(scrubbedText.contains("hbGciOiJub25lIn0"))
        assertFalse(scrubbedText.contains("abc99887766"))
        assertTrue(scrubbedText.contains("HTTP 404"))
        assertTrue(scrubbedText.contains("ok=1"))

        val rawJson = """{"refresh_token":"tok_val_1234567890","nested":{"apiKey":"sk-1234567890abcdefghij"},"threadId":"thr_1"}"""
        val scrubbedJson = SettingsDiagnosticsCopy.formatRedactedJsonReport(rawJson)
        val parsed = JSONObject(scrubbedJson)
        assertEquals("[REDACTED]", parsed.getString("refresh_token"))
        assertEquals("[REDACTED]", parsed.getJSONObject("nested").getString("apiKey"))
        assertEquals("thr_1", parsed.getString("threadId"))

        // UTF-8 safe 256 KiB cap preserves valid characters on multi-byte Korean text.
        val oversized = "가".repeat(100_000)
        val capped = RustWave2SettingsAdapter.redactDiagnosticsText(oversized)
        assertTrue(capped.toByteArray(Charsets.UTF_8).size <= 256 * 1024)
        assertFalse(capped.endsWith('\uFFFD'))

        // SettingsDiagnosticsViewModel automatically redacts crash & stream exports before copy.
        val vm = SettingsDiagnosticsViewModel(
            crashes = {
                SettingsCrashLogSnapshot(
                    records = listOf(
                        SettingsCrashRecord(
                            timestampMillis = 1_700_000_000_000L,
                            timestampLabel = "now",
                            description = "crash",
                            detail = "Failed request with Authorization: Bearer $syntheticJwt",
                        ),
                    ),
                )
            },
            streams = { listOf("thread=thr_1 url=https://h.test/?access_token=secret999&ok=1") },
            version = "2.0.0",
            build = "42",
            clock = { 1_700_000_000_000L },
        )
        vm.load()
        runCurrent()

        var copiedCrash = ""
        assertTrue(vm.copyCrashReport { copiedCrash = it; true })
        assertTrue(copiedCrash.contains("[REDACTED]"))
        assertFalse(copiedCrash.contains("hbGciOiJub25lIn0"))

        var copiedStream = ""
        assertTrue(vm.copyStreamReport { copiedStream = it; true })
        assertTrue(copiedStream.contains("[REDACTED]"))
        assertFalse(copiedStream.contains("secret999"))
        assertTrue(copiedStream.contains("thread=thr_1"))
    }

    @Test
    fun liveSettingsSuiteRoutesPrefsNotificationsAndSecondaryRpcsThroughRustAdapters() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val (client, socketId) = attachLiveClient(bridge, dispatcher)

        bridge.emitInboundFrame(
            "env-hub-1",
            socketId,
            JSONObject()
                .put("type", "settings")
                .put(
                    "settings",
                    JSONObject().put(
                        "notifications",
                        JSONObject()
                            .put("agentScope", "owned_agents_only")
                            .put("quietHours", JSONObject().put("enabled", true).put("start", "23:00").put("end", "07:00"))
                            .put("turnCompleteMode", "long_only")
                            .put("phoneOnlyWhenAway", true)
                            .put("awayAfterSecs", 120)
                            .put("heldEscalationSecs", 30)
                            .put("muteExemptNeedsYou", false)
                            .put("customHostFlag", "keep-me"),
                    ),
                )
                .toString(),
        )
        runCurrent()

        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "update_settings" -> true to "{}"
                "list_scheduled_tasks" -> true to JSONObject().put("scheduledTasks", JSONArray()).toString()
                "memory_list_files" -> true to JSONObject().put("memoryFiles", JSONArray()).toString()
                "bot_channel" -> true to JSONObject().put("connections", JSONArray()).toString()
                "list_webhook_deliveries" -> true to JSONObject().put(
                    "deliveries",
                    JSONArray().put(JSONObject().put("deliveryId", "whdel-99").put("status", "delivered").put("receivedAt", "2026-12-20T01:00:00Z")),
                ).toString()
                "rescan_global_skills" -> true to JSONObject().put(
                    "globalSkills",
                    JSONObject()
                        .put("globalSkillsDir", "/Users/dev/.agents/skills")
                        .put("skills", JSONArray().put(JSONObject().put("name", "goat2").put("description", "GOAT 2").put("builtIn", true))),
                ).toString()
                "read_appearance" -> true to JSONObject().put("theme", "ocean").put("colorScheme", "dark").toString()
                else -> true to "{}"
            }
        }

        val service = client.settingsSuite as LiveSettingsSuiteService
        val initialLoad = service.loadSnapshot()
        assertTrue(initialLoad is M4CResult.Success)

        // 1. Local preferences route through RustPreferencesStoreAdapter.
        val themeRes = service.apply(SettingsMutation.Choose(SettingsControlIds.APPEARANCE_SCHEME, SettingsColorScheme.DARK.ordinal))
        assertTrue(themeRes is M4CResult.Success)
        val syncRes = service.apply(SettingsMutation.Toggle(SettingsControlIds.APPEARANCE_SYNC_COMPUTER, false))
        assertTrue(syncRes is M4CResult.Success)
        val prefSnap = service.preferencesStoreSnapshot()
        assertEquals(RustThemePreference.DARK, prefSnap.theme)
        assertFalse(prefSnap.syncHostTheme)

        // 2. Host notification partial patch routes through SettingsSuiteStoreHandle and preserves sibling keys!
        val awayRes = service.apply(SettingsMutation.Toggle(SettingsControlIds.NOTIFICATIONS_ONLY_AWAY, false))
        assertTrue(awayRes is M4CResult.Success)
        val updateRpc = bridge.sentRpcs.last { it.method == "update_settings" }
        val sentNotifs = JSONObject(updateRpc.paramsJson).getJSONObject("notifications")
        assertFalse(sentNotifs.getBoolean("phoneOnlyWhenAway"))
        assertEquals("owned_agents_only", sentNotifs.getString("agentScope"))
        assertEquals("keep-me", sentNotifs.getString("customHostFlag"))
        assertTrue(service.settingsStoreRevision("env-hub-1") > 0L)

        // 3. PAR-12 secondary RPCs validate and hydrate through RustWave2SettingsAdapter.
        val deliveries = service.listWebhookDeliveries("env-hub-1", "sched-1")
        assertTrue("Expected success: $deliveries", deliveries is M4CResult.Success)
        assertEquals("whdel-99", (deliveries as M4CResult.Success).value.single().deliveryId)

        val skills = service.rescanGlobalSkills("env-hub-1")
        assertTrue("Expected success: $skills", skills is M4CResult.Success)
        assertEquals("goat2", (skills as M4CResult.Success).value.skills.single().name)

        val appearance = service.readAppearance("env-hub-1")
        assertTrue("Expected success: $appearance", appearance is M4CResult.Success)
        assertEquals("ocean", (appearance as M4CResult.Success).value.theme)

        // Invalid blank taskId fails closed before hitting RPC transport.
        val invalidDeliveries = service.listWebhookDeliveries("env-hub-1", "   ")
        assertTrue(invalidDeliveries is M4CResult.Failure)
    }

    @Test
    fun adaptersSupportZeroReflectionOverridesAndFailClosedOnMalformedInputs() {
        var prefCalls = 0
        RustPreferencesStoreAdapter.setFactoryOverrideForTests {
            object : RustPreferencesStoreBinding {
                private var snap = RustClientPreferences(theme = RustThemePreference.LIGHT)
                override fun snapshot(): RustClientPreferences = snap
                override fun revision(): Long = prefCalls.toLong()
                override fun applyPatchJson(patchJson: String): RustClientPreferences {
                    prefCalls++
                    snap = snap.copy(theme = RustThemePreference.DARK)
                    return snap
                }
                override fun toJson(): String = """{"theme":"dark"}"""
                override fun resetDefaults(): RustClientPreferences = RustClientPreferences()
            }
        }
        val prefStore = RustPreferencesStoreAdapter.open()
        assertEquals(RustThemePreference.DARK, prefStore.applyPatchJson("""{"theme":"dark"}""").theme)
        assertEquals(1, prefCalls)

        var redactorCalls = 0
        RustWave2SettingsAdapter.setOverridesForTests(
            redactor = object : RustDiagnosticsRedactorBinding {
                override fun redactDiagnosticsText(text: String): String { redactorCalls++; return "SCRUBBED:$text" }
                override fun redactDiagnosticsJson(rawJson: String): String { redactorCalls++; return """{"scrubbed":true}""" }
            },
        )
        assertEquals("SCRUBBED:hi", RustWave2SettingsAdapter.redactDiagnosticsText("hi"))
        assertEquals("""{"scrubbed":true}""", RustWave2SettingsAdapter.redactDiagnosticsJson("{}"))
        assertEquals(2, redactorCalls)
        RustWave2SettingsAdapter.resetForTests()

        // Malformed JSON falls back to text redaction (matching Rust redact_diagnostics_json_str).
        val malformed = "not-json Authorization: Bearer sk-abcdefghijklmnop1234"
        val scrubbedMalformed = RustWave2SettingsAdapter.redactDiagnosticsJson(malformed)
        assertTrue(scrubbedMalformed.contains("[REDACTED]"))
        assertFalse(scrubbedMalformed.contains("sk-abcdefghijklmnop1234"))

        // SettingsSuiteStore capacity cap (64 envs) and blank/control IDs fail closed.
        val store = RustWave2SettingsAdapter.openSettingsStore()
        for (i in 1..64) {
            store.hydrateSectionJson("env-$i", RustSettingsSection.APPEARANCE, """{"theme":"ocean"}""")
        }
        try {
            store.hydrateSectionJson("env-65", RustSettingsSection.APPEARANCE, """{"theme":"ocean"}""")
            fail("Expected capacity failure on 65th environment")
        } catch (_: IllegalArgumentException) {
            // expected
        }
        try {
            store.buildRotateWebhookToken("r1", "c1", "bad\nid")
            fail("Expected control-char rejection")
        } catch (_: IllegalArgumentException) {
            // expected
        }
    }

    private class InMemorySecretStore : SecureSecretStore {
        private val map = ConcurrentHashMap<String, String>()
        override fun getString(key: String): String? = map[key]
        override fun putString(key: String, value: String): Boolean { map[key] = value; return true }
        override fun remove(key: String): Boolean = map.remove(key) != null
        override fun contains(key: String): Boolean = map.containsKey(key)
    }

    private fun TestScope.attachLiveClient(
        bridge: FakeNativeClientBridge,
        dispatcher: kotlinx.coroutines.CoroutineDispatcher,
        envId: String = "env-hub-1",
    ): Pair<LiveGoatCoreClient, String> {
        val appContext = RuntimeEnvironment.getApplication()
        val store = InMemorySecretStore()
        store.putString(
            LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
            JSONArray().put(
                JSONObject()
                    .put("environmentId", envId)
                    .put("label", "Mac Studio")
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
        runCurrent()
        return client to socketId
    }
}
