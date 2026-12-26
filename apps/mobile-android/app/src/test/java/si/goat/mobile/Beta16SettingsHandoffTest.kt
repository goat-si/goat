package si.goat.mobile

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.os.Build
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.InboxBucket
import si.goat.mobile.core.models.InboxItem
import si.goat.mobile.core.models.InboxItemKind
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.FleetStatus
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.inbox.HandoffExpiringClipboard
import si.goat.mobile.features.inbox.InboxHandoffAction
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxQueueSnapshot
import si.goat.mobile.features.inbox.InboxQueueViewModel
import si.goat.mobile.features.inbox.InboxViewModel
import si.goat.mobile.features.inbox.inboxHostIsOffline
import si.goat.mobile.features.inbox.inboxLiveActionableBadgeCount
import si.goat.mobile.features.inbox.inboxLiveQueueItems
import si.goat.mobile.features.inbox.maskHandoffUserCode
import si.goat.mobile.features.inbox.validatedHandoffSignInUrl
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.PreviewSettingsSuiteService
import si.goat.mobile.features.settings.SettingsBeta16Service
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.SettingsSuiteViewModelHolder
import si.goat.mobile.features.settings.pages.LiveVoiceByokCodec
import si.goat.mobile.features.settings.pages.LiveVoiceByokProvider
import si.goat.mobile.features.settings.pages.LiveVoiceHearingProvider
import si.goat.mobile.features.settings.pages.LiveVoiceKeySource
import si.goat.mobile.features.settings.pages.LiveVoiceSettings
import si.goat.mobile.features.settings.pages.LiveVoiceSpeakingProvider
import si.goat.mobile.features.settings.pages.ServerAgentToolListing
import si.goat.mobile.features.settings.pages.ServerControlsPatch
import si.goat.mobile.features.settings.pages.ServerControlsWireCodec
import si.goat.mobile.features.settings.pages.SettingsControl
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsPageUi
import si.goat.mobile.features.settings.pages.SettingsPages
import si.goat.mobile.features.settings.pages.SettingsSkillsScopeFilter
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.preview.SettingsSuiteFixtures
import java.io.File
import java.util.concurrent.ConcurrentHashMap

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [Build.VERSION_CODES.TIRAMISU])
class Beta16SettingsHandoffTest {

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

    // ---- S5-01: Live Voice BYOK (PR #6862 parity) ----

    @Test
    fun s5_01_liveVoiceByokCodecEnforcesNoConsumerOauthProxyingAndParsesSnapshot() {
        val validJson = JSONObject()
            .put("consumerOauthProxyingAllowed", false)
            .put(
                "providers",
                JSONArray().put(
                    JSONObject()
                        .put("provider", "openai")
                        .put("label", "OpenAI")
                        .put("hasStoredKey", true)
                        .put("keySource", "vault")
                        .put("ready", true)
                        .put("supportsRealtime", true)
                        .put("supportsStt", true)
                        .put("supportsTts", true)
                        .put("defaultVoice", "alloy")
                        .put(
                            "voices",
                            JSONArray()
                                .put(JSONObject().put("id", "alloy").put("name", "Alloy"))
                                .put(JSONObject().put("id", "verse").put("name", "Verse")),
                        ),
                ),
            )
            .put(
                "settings",
                JSONObject()
                    .put("hearingProvider", "openai")
                    .put("speakingProvider", "openai")
                    .put("voices", JSONObject().put("openai", "verse"))
                    .put("models", JSONObject().put("openai", "gpt-4o-transcribe")),
            )
            .toString()

        val parsed = LiveVoiceByokCodec.parseSnapshot(validJson)
        assertNotNull(parsed)
        assertFalse(parsed!!.consumerOauthProxyingAllowed)
        assertEquals(1, parsed.providers.size)
        assertEquals(LiveVoiceByokProvider.OPENAI, parsed.providers[0].provider)
        assertEquals(LiveVoiceKeySource.VAULT, parsed.providers[0].keySource)
        assertEquals(LiveVoiceHearingProvider.OPENAI, parsed.settings.hearingProvider)
        assertEquals(LiveVoiceSpeakingProvider.OPENAI, parsed.settings.speakingProvider)
        assertEquals("verse", parsed.settings.voices["openai"])

        // Structural security invariant: consumerOauthProxyingAllowed=true AND non-boolean "false" MUST be rejected.
        val forbiddenJson = JSONObject(validJson).put("consumerOauthProxyingAllowed", true).toString()
        assertNull(LiveVoiceByokCodec.parseSnapshot(forbiddenJson))
        val stringFalseJson = JSONObject(validJson).put("consumerOauthProxyingAllowed", "false").toString()
        assertNull("Non-boolean string \"false\" must be rejected", LiveVoiceByokCodec.parseSnapshot(stringFalseJson))

        // Live Voice BYOK availability follows connected host presence on Settings > Microphone.
        val connectedSnap = SettingsSuiteFixtures.snapshot()
        assertTrue(si.goat.mobile.features.settings.pages.liveVoiceByokAvailable(connectedSnap))
        assertFalse(
            si.goat.mobile.features.settings.pages.liveVoiceByokAvailable(
                connectedSnap.copy(environments = connectedSnap.environments.map { it.copy(connected = false) }),
            ),
        )
    }

    @Test
    fun s5_01_liveVoiceByokPenHttpWriteOnlyKeyVaultAndVoiceCatalog() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val envId = "env-b16-voice"
        val httpCalls = mutableListOf<Triple<String, String, String?>>()
        val storedKeys = mutableSetOf<String>()
        var currentHearing = "local"
        var currentSpeaking = "auto"

        fun snapshotJson(): String = JSONObject()
            .put("consumerOauthProxyingAllowed", false)
            .put(
                "providers",
                JSONArray()
                    .put(
                        JSONObject()
                            .put("provider", "openai")
                            .put("label", "OpenAI")
                            .put("hasStoredKey", "openai" in storedKeys)
                            .put("keySource", if ("openai" in storedKeys) "vault" else "none")
                            .put("ready", "openai" in storedKeys)
                            .put("defaultVoice", "alloy")
                            .put("voices", JSONArray().put(JSONObject().put("id", "alloy").put("name", "Alloy"))),
                    )
                    .put(
                        JSONObject()
                            .put("provider", "elevenlabs")
                            .put("label", "ElevenLabs")
                            .put("hasStoredKey", "elevenlabs" in storedKeys)
                            .put("keySource", if ("elevenlabs" in storedKeys) "vault" else "none")
                            .put("ready", "elevenlabs" in storedKeys)
                            .put("defaultVoice", "rachel")
                            .put("voices", JSONArray().put(JSONObject().put("id", "rachel").put("name", "Rachel"))),
                    ),
            )
            .put(
                "settings",
                JSONObject()
                    .put("hearingProvider", currentHearing)
                    .put("speakingProvider", currentSpeaking)
                    .put("voices", JSONObject())
                    .put("models", JSONObject()),
            )
            .toString()

        val bridge = FakeNativeClientBridge()
        val (client, _) = attachLiveClient(
            bridge = bridge,
            dispatcher = dispatcher,
            envId = envId,
            httpHandler = { method, path, bodyStr ->
                httpCalls.add(Triple(method, path, bodyStr))
                val body = bodyStr?.takeIf { it.isNotBlank() }?.let { runCatching { JSONObject(it) }.getOrNull() }
                when {
                    method == "GET" && path == "/api/speech/live/providers" -> 200 to snapshotJson()
                    method == "PUT" && path == "/api/speech/live/providers/openai/key" -> {
                        val key = body?.optString("apiKey").orEmpty()
                        assertTrue("API key must be non-blank on PUT", key.isNotBlank())
                        storedKeys.add("openai")
                        200 to snapshotJson()
                    }
                    method == "DELETE" && path == "/api/speech/live/providers/openai/key" -> {
                        storedKeys.remove("openai")
                        200 to snapshotJson()
                    }
                    method == "PUT" && path == "/api/speech/live/settings" -> {
                        currentHearing = body?.optString("hearingProvider", "local") ?: "local"
                        currentSpeaking = body?.optString("speakingProvider", "auto") ?: "auto"
                        200 to snapshotJson()
                    }
                    method == "GET" && path == "/api/speech/live/providers/elevenlabs/voices" -> 200 to JSONArray()
                        .put(JSONObject().put("id", "rachel").put("name", "Rachel"))
                        .put(JSONObject().put("id", "adam").put("name", "Adam"))
                        .toString()
                    else -> 404 to "{}"
                }
            },
        )
        val service = client.settingsSuite as SettingsBeta16Service

        val initial = service.fetchLiveVoiceByokProviders(envId)
        assertTrue(initial is M4CResult.Success)
        assertFalse((initial as M4CResult.Success).value.providers.first { it.provider == LiveVoiceByokProvider.OPENAI }.ready)

        val saved = service.saveLiveVoiceByokProviderKey(envId, LiveVoiceByokProvider.OPENAI, "sk-live-secret-123")
        assertTrue(saved is M4CResult.Success)
        assertTrue((saved as M4CResult.Success).value.providers.first { it.provider == LiveVoiceByokProvider.OPENAI }.hasStoredKey)

        val updated = service.updateLiveVoiceByokSettings(
            envId,
            LiveVoiceSettings(
                hearingProvider = LiveVoiceHearingProvider.OPENAI,
                speakingProvider = LiveVoiceSpeakingProvider.OPENAI,
            ),
        )
        assertTrue(updated is M4CResult.Success)
        assertEquals(LiveVoiceHearingProvider.OPENAI, (updated as M4CResult.Success).value.settings.hearingProvider)

        val voices = service.fetchLiveVoiceByokProviderVoices(envId, LiveVoiceByokProvider.ELEVENLABS)
        assertTrue(voices is M4CResult.Success)
        assertEquals(listOf("rachel", "adam"), (voices as M4CResult.Success).value.map { it.id })

        val removed = service.removeLiveVoiceByokProviderKey(envId, LiveVoiceByokProvider.OPENAI)
        assertTrue(removed is M4CResult.Success)
        assertFalse((removed as M4CResult.Success).value.providers.first { it.provider == LiveVoiceByokProvider.OPENAI }.hasStoredKey)

        assertTrue(httpCalls.any { it.first == "PUT" && it.second == "/api/speech/live/providers/openai/key" })
        assertTrue(httpCalls.any { it.first == "DELETE" && it.second == "/api/speech/live/providers/openai/key" })
        assertTrue(httpCalls.any { it.first == "PUT" && it.second == "/api/speech/live/settings" })
    }

    @Test
    fun s5_01_liveVoiceByokControllerWipesDraftOnSaveCancelAndEnvSwitch() = runTest {
        val preview = PreviewSettingsSuiteService()
        val vm = SettingsSuiteViewModel(preview)
        vm.load()
        advanceUntilIdle()

        val controller = vm.beta16
        controller.loadLiveVoiceByok("env-studio")
        advanceUntilIdle()

        controller.beginEditingByokKey(LiveVoiceByokProvider.OPENAI)
        controller.updateByokDraftKey("sk-sensitive-ephemeral")
        assertEquals("sk-sensitive-ephemeral", controller.state.value.liveVoiceDraftKey)

        // Blank key rejected without calling service
        controller.updateByokDraftKey("   ")
        controller.saveByokKey()
        advanceUntilIdle()
        assertNotNull(controller.state.value.liveVoiceProviderErrors[LiveVoiceByokProvider.OPENAI])

        // Valid save wipes draft key immediately
        controller.updateByokDraftKey("sk-valid-key-999")
        controller.saveByokKey()
        advanceUntilIdle()
        assertEquals("", controller.state.value.liveVoiceDraftKey)
        assertNull(controller.state.value.liveVoiceEditingProvider)
        assertTrue(
            controller.state.value.liveVoiceConfig?.providers
                ?.firstOrNull { it.provider == LiveVoiceByokProvider.OPENAI }
                ?.hasStoredKey == true,
        )

        // Cancel wipes draft key
        controller.beginEditingByokKey(LiveVoiceByokProvider.ELEVENLABS)
        controller.updateByokDraftKey("sk-cancel-wipe")
        controller.cancelEditingByokKey()
        assertEquals("", controller.state.value.liveVoiceDraftKey)
        assertNull(controller.state.value.liveVoiceEditingProvider)
    }

    // ---- S5-04: Writable Server Controls + Computer Use + Strictly Read-Only Strict Input Guards ----

    @Test
    fun captureRedactionIsReadFromTheHostAndLeftOutWhenItIsUnknown() {
        val read = { json: String -> ServerControlsWireCodec.decodeFromHostSettings(org.json.JSONObject(json)).browserCaptureRedaction }
        assertEquals("skip-localhost", read("""{"browserCaptureRedaction":"skip-localhost"}"""))
        assertNull(read("{}"))
        assertEquals("On every site except localhost", si.goat.mobile.features.settings.pages.captureRedactionLabel("skip-localhost"))
        assertEquals("Off", si.goat.mobile.features.settings.pages.captureRedactionLabel("off"))
        assertNull(si.goat.mobile.features.settings.pages.captureRedactionLabel("some-later-mode"))
    }

    @Test
    fun s5_04_serverControlsWireCodecEncodesCanonicalKeysAndNeverEncodesStrictInputGuards() {
        val patch = ServerControlsPatch(
            enableCua = true,
            finalConfirm = true,
            enableAgentBrowserAccess = false,
            blockedBrowserHosts = listOf("mail.google.com", "bank.example.com"),
            disabledBuiltInSkills = listOf("goat-docs", "computer-use"),
            disabledGlobalSkills = listOf("legacy-skill"),
            agentToolListing = ServerAgentToolListing.CORE_EVAL,
            newWorktreesStartFromOrigin = true,
        )
        val encoded = ServerControlsWireCodec.encodeGoat2Patch(patch)
        assertEquals(true, encoded.getBoolean("computerUseEnabled"))
        assertEquals(true, encoded.getBoolean("finalConfirm"))
        assertEquals(false, encoded.getBoolean("enableAgentBrowserAccess"))
        assertEquals(2, encoded.getJSONArray("blockedBrowserHosts").length())
        assertEquals(2, encoded.getJSONArray("disabledBuiltInSkills").length())
        assertEquals(1, encoded.getJSONArray("disabledGlobalSkills").length())
        assertEquals("core_eval", encoded.getString("agentToolListing"))
        assertEquals(true, encoded.getBoolean("newWorktreesStartFromOrigin"))
        // Strict Input Guards, keepAwakeWhileAgentsWork, and automaticServerUpdates MUST NEVER be encoded.
        assertFalse(encoded.has("cuaStrictInputGuards"))
        assertFalse(encoded.has("keepAwakeWhileAgentsWork"))
        assertFalse(encoded.has("automaticServerUpdates"))

        // P0 #1: cuaStrictInputGuards defaults to null ("Unknown"), and explicit JSON null clears cached true.
        val defaults = si.goat.mobile.features.settings.SettingsServerControls()
        assertNull(defaults.cuaStrictInputGuards)
        assertEquals("Unknown", ServerControlsWireCodec.strictInputGuardsDisplayValue(defaults.cuaStrictInputGuards))
        val cachedTrue = defaults.copy(cuaStrictInputGuards = true)
        val absentKept = ServerControlsWireCodec.decodeFromHostSettings(JSONObject(), fallback = cachedTrue)
        assertEquals(true, absentKept.cuaStrictInputGuards)
        val explicitNull = ServerControlsWireCodec.decodeFromHostSettings(
            JSONObject().put("cuaStrictInputGuards", JSONObject.NULL),
            fallback = cachedTrue,
        )
        assertNull("Explicit JSON null must clear stale cached cuaStrictInputGuards", explicitNull.cuaStrictInputGuards)
        assertEquals("Unknown", ServerControlsWireCodec.strictInputGuardsDisplayValue(explicitNull.cuaStrictInputGuards))

        // P2 #12: parseComputerUseReadiness parses emergencyStopped / stopped from host payload.
        val (_, stoppedReadiness) = ServerControlsWireCodec.parseComputerUseReadiness(
            JSONObject().put("state", "ready").put("emergencyStopped", true).toString(),
        )
        assertTrue(stoppedReadiness.emergencyStopped)
    }

    @Test
    fun s5_04_writableServerControlsAndStrictlyReadOnlyStrictInputGuards() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val envId = "env-b16-controls"
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { req ->
            when (req.method) {
                "computer_use_permissions" -> true to JSONObject()
                    .put("platform", "macos")
                    .put("state", "ready")
                    .put("enabled", false)
                    .put("accessibility", "granted")
                    .put("screenRecording", "granted")
                    .toString()
                "rescan_global_skills" -> true to JSONObject()
                    .put("globalSkillsDir", "/Users/dev/.goat/skills")
                    .put(
                        "skills",
                        JSONArray()
                            .put(
                                JSONObject()
                                    .put("name", "goat-discipline")
                                    .put("description", "Development discipline")
                                    .put("scope", "builtin")
                                    .put("enabled", true),
                            )
                            .put(
                                JSONObject()
                                    .put("name", "goat-docs")
                                    .put("description", "GOAT user guide answers")
                                    .put("scope", "builtin")
                                    .put("enabled", false),
                            )
                            .put(
                                JSONObject()
                                    .put("name", "team-deploy")
                                    .put("description", "Deploy staging service")
                                    .put("path", "/Users/dev/.goat/skills/team-deploy/SKILL.md")
                                    .put("scope", "global")
                                    .put("enabled", true),
                            ),
                    )
                    .toString()
                "update_settings" -> true to JSONObject().put("settings", JSONObject(req.paramsJson)).toString()
                else -> true to "{}"
            }
        }
        val (client, _) = attachLiveClient(bridge, dispatcher, envId = envId)
        val service = client.settingsSuite as SettingsBeta16Service

        // Hydrate server controls including computer_use_permissions and built-in skills
        val loaded = service.loadServerControls(envId)
        assertTrue(loaded is M4CResult.Success)
        val state = (loaded as M4CResult.Success).value
        assertFalse(state.enableCua)
        assertTrue("goat-docs" in state.disabledBuiltInSkills)

        // Write computerUseEnabled + finalConfirm + enableAgentBrowserAccess via canonical update_settings
        val updated = service.updateServerControls(
            envId,
            ServerControlsPatch(
                enableCua = true,
                finalConfirm = true,
                enableAgentBrowserAccess = true,
            ),
        )
        assertTrue(updated is M4CResult.Success)
        val after = (updated as M4CResult.Success).value
        assertTrue(after.enableCua)
        assertTrue(after.finalConfirm)
        assertTrue(after.enableAgentBrowserAccess)

        val sentUpdate = bridge.sentRpcs.last { it.method == "update_settings" }
        val sentParams = JSONObject(sentUpdate.paramsJson)
        assertEquals(true, sentParams.getBoolean("computerUseEnabled"))
        assertEquals(true, sentParams.getBoolean("finalConfirm"))
        assertFalse("cuaStrictInputGuards must NEVER be sent from mobile", sentParams.has("cuaStrictInputGuards"))

        // Agent Behavior page MUST expose Strict input guards strictly as read-only Info (NEVER Toggle)
        val snap = SettingsSuiteFixtures.snapshot().let {
            it.copy(server = it.server.copy(cuaStrictInputGuards = true, enableCua = true))
        }
        val agentPage = SettingsPages.build(SettingsRoute.AGENT_BEHAVIOR, snap, SettingsPageUi())
        val allControls = agentPage.sections.flatMap { it.controls }
        val strictGuardControl = allControls.firstOrNull { it.id == SettingsControlIds.SERVER_CUA_STRICT_INPUT_GUARDS }
        assertNotNull("Strict input guards row must be rendered on Agent behavior", strictGuardControl)
        assertTrue(
            "Strict input guards MUST be read-only SettingsControl.Info, never writable Toggle",
            strictGuardControl is SettingsControl.Info,
        )
        assertEquals("On", (strictGuardControl as SettingsControl.Info).value)
    }

    // ---- P1: Built-in & Global Skills UI in Settings ----

    @Test
    fun p1_skillsControllerRescansFiltersAndTogglesBuiltInAndGlobalSkills() = runTest {
        val preview = PreviewSettingsSuiteService()
        val vm = SettingsSuiteViewModel(preview)
        vm.load()
        advanceUntilIdle()

        val controller = vm.beta16
        controller.loadSkills("env-studio")
        advanceUntilIdle()

        val skillsState = controller.state.value
        assertTrue(skillsState.skillsLoaded)
        assertTrue(skillsState.allSkills.any { it.isBuiltIn })
        assertTrue(skillsState.allSkills.any { !it.isBuiltIn })

        // Scope filter
        controller.setSkillsScopeFilter(SettingsSkillsScopeFilter.BUILT_IN)
        assertTrue(controller.filteredSkills().all { it.isBuiltIn })
        controller.setSkillsScopeFilter(SettingsSkillsScopeFilter.GLOBAL)
        assertTrue(controller.filteredSkills().all { !it.isBuiltIn })
        controller.setSkillsScopeFilter(SettingsSkillsScopeFilter.ALL)

        // Search filter
        val targetGlobal = skillsState.allSkills.first { !it.isBuiltIn }
        controller.setSkillsSearchQuery(targetGlobal.name)
        assertEquals(listOf(targetGlobal.name), controller.filteredSkills().map { it.name })
        controller.setSkillsSearchQuery("")

        // Toggle built-in skill off -> updates disabledBuiltInSkills
        val builtIn = skillsState.allSkills.first { it.isBuiltIn }
        val initialEnabled = builtIn.enabled
        controller.toggleSkill(builtIn.name, isBuiltIn = true, enabled = !initialEnabled)
        advanceUntilIdle()
        val afterBuiltIn = controller.state.value.allSkills.first { it.name == builtIn.name }
        assertEquals(!initialEnabled, afterBuiltIn.enabled)

        // Toggle global skill off -> updates disabledGlobalSkills
        val initialGlobalEnabled = targetGlobal.enabled
        controller.toggleSkill(targetGlobal.name, isBuiltIn = false, enabled = !initialGlobalEnabled)
        advanceUntilIdle()
        val afterGlobal = controller.state.value.allSkills.first { it.name == targetGlobal.name }
        assertEquals(!initialGlobalEnabled, afterGlobal.enabled)
    }

    // ---- S3-05: Two-Step Human Handoff Completion ----

    @Test
    fun s3_05_handoffUrlValidationUserCodeMaskingAndExpiringClipboard() = runTest {
        // Strict sign-in URL validation
        assertEquals(
            "https://auth.example.com/device?code=1",
            validatedHandoffSignInUrl("  https://auth.example.com/device?code=1  "),
        )
        assertEquals("http://localhost:8080/login", validatedHandoffSignInUrl("http://localhost:8080/login"))
        assertNull(validatedHandoffSignInUrl("javascript:alert(1)"))
        assertNull(validatedHandoffSignInUrl("file:///etc/passwd"))
        assertNull(validatedHandoffSignInUrl("data:text/html,<script>alert(1)</script>"))
        assertNull(validatedHandoffSignInUrl("intent://evil#Intent;end"))
        assertNull(validatedHandoffSignInUrl("https://"))
        assertNull(validatedHandoffSignInUrl("   "))

        // Masked userCode must not expose plaintext characters
        val masked = maskHandoffUserCode("WXYZ-9876")
        assertFalse(masked.contains("WXYZ"))
        assertFalse(masked.contains("9876"))
        assertTrue(masked.contains("\u2022"))
        assertTrue(masked.contains("-"))

        // Expiring clipboard copy marks sensitive + clears after TTL
        val context = RuntimeEnvironment.getApplication()
        val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        clipboard.setPrimaryClip(ClipData.newPlainText("seed", "initial"))

        val expiring = HandoffExpiringClipboard(context, backgroundScope, ttlMs = 60_000L)
        expiring.copySensitive(label = "Verification code", value = "WXYZ-9876")
        assertEquals("WXYZ-9876", clipboard.primaryClip?.getItemAt(0)?.text?.toString())
        assertEquals(
            true,
            clipboard.primaryClipDescription?.extras?.getBoolean(ClipDescription.EXTRA_IS_SENSITIVE),
        )

        advanceTimeBy(60_500L)
        advanceUntilIdle()
        val afterExpiry = clipboard.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.text?.toString().orEmpty()
        assertFalse("Sensitive userCode must be cleared after expiry", afterExpiry.contains("WXYZ-9876"))
    }

    @Test
    fun s3_05_twoStepHandoffTakeOverReturnsHandoffHumanThenResolveAcceptClearsIt() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val envId = "env-b16-handoff"
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { req ->
            when (req.method) {
                "handoff_take_over" -> true to JSONObject()
                    .put(
                        "handoffTakeOver",
                        JSONObject()
                            .put("requestId", "req-h1")
                            .put("takenOver", true)
                            .put(
                                "human",
                                JSONObject()
                                    .put("location", "Sign in on GitHub")
                                    .put("url", "https://github.com/login/device")
                                    .put("userCode", "ABCD-EFGH")
                                    .put("fingerprint", "SHA256:abc123")
                                    .put("command", "ssh-copy-id host"),
                            ),
                    )
                    .toString()
                "resolve_request" -> true to JSONObject().put("resolved", true).toString()
                else -> true to "{}"
            }
        }
        val (client, socketId) = attachLiveClient(bridge, dispatcher, envId = envId)
        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject()
                .put("type", "inbox")
                .put(
                    "items",
                    JSONArray().put(
                        JSONObject()
                            .put("id", "dec-h1")
                            .put("kind", "handoff")
                            .put("title", "Sign in to continue")
                            .put("summary", "Complete device verification")
                            .put("pending", JSONObject().put("threadId", "thr-1").put("requestId", "req-h1")),
                    ),
                )
                .toString(),
        )
        runCurrent()

        val inboxClient = client as InboxQueueClient
        val queueItem = inboxClient.inboxQueue.value.items.firstOrNull { it.requestId == "req-h1" }
        assertNotNull("Handoff item must be projected into inboxQueue", queueItem)
        assertFalse(queueItem!!.handoffOpened)
        assertNull(queueItem.handoffHuman)

        val queueVm = InboxQueueViewModel(inboxClient, backgroundScope)
        // Step 1: Review request -> handoff_take_over -> returns HandoffHuman
        queueVm.handoff(queueItem, InboxHandoffAction.OPENED)
        runCurrent()

        val takeOverRpc = bridge.sentRpcs.firstOrNull { it.method == "handoff_take_over" }
        assertNotNull("Step 1 must dispatch handoff_take_over", takeOverRpc)
        assertEquals("req-h1", JSONObject(takeOverRpc!!.paramsJson).getString("requestId"))

        val openedHuman = queueVm.actions.value.openedHandoffs[queueItem.id]
            ?: inboxClient.inboxQueue.value.items.firstOrNull { it.id == queueItem.id }?.handoffHuman
        assertNotNull("Step 1 must expose parsed HandoffHuman", openedHuman)
        assertEquals("Sign in on GitHub", openedHuman!!.location)
        assertEquals("https://github.com/login/device", openedHuman.url)
        assertEquals("ABCD-EFGH", openedHuman.userCode)
        assertEquals("SHA256:abc123", openedHuman.fingerprint)
        assertEquals("ssh-copy-id host", openedHuman.command)

        // Step 2: Confirm completion -> resolve_request with outcome: "accept" and clears HandoffHuman
        val openedItem = inboxClient.inboxQueue.value.items.first { it.id == queueItem.id }
        assertTrue(openedItem.handoffOpened)
        queueVm.handoff(openedItem, InboxHandoffAction.COMPLETED)
        runCurrent()

        val resolveRpc = bridge.sentRpcs.lastOrNull { it.method == "resolve_request" }
        assertNotNull("Step 2 must dispatch resolve_request", resolveRpc)
        val resolveParams = JSONObject(resolveRpc!!.paramsJson)
        assertEquals("req-h1", resolveParams.getString("requestId"))
        assertEquals("accept", resolveParams.getString("outcome"))
        assertNull("Sensitive HandoffHuman must be wiped after completion", queueVm.actions.value.openedHandoffs[queueItem.id])
        queueVm.close()
    }

    @Test
    fun r1_cgate_regressions_byokEnvSwitchBusy_skillPreservationRollback_strictGuardDesktopOnly_signinAndClipboardClear() = runTest {
        // 1. BYOK env switch while mutation in-flight unlocks liveVoiceBusy and ignores stale response.
        val slowSaveGate = CompletableDeferred<Unit>()
        val basePreview = PreviewSettingsSuiteService()
        var failSkillUpdate = false
        val controlledService = object : si.goat.mobile.features.settings.SettingsSuiteService by basePreview, SettingsBeta16Service by basePreview {
            override suspend fun saveLiveVoiceByokProviderKey(
                environmentId: String,
                provider: LiveVoiceByokProvider,
                apiKey: String,
            ): M4CResult<si.goat.mobile.features.settings.pages.LiveVoiceByokConfigSnapshot> {
                if (environmentId == "env-a") slowSaveGate.await()
                return basePreview.saveLiveVoiceByokProviderKey(environmentId, provider, apiKey)
            }

            override suspend fun updateServerControls(
                environmentId: String,
                patch: ServerControlsPatch,
            ): M4CResult<si.goat.mobile.features.settings.SettingsServerControls> {
                if (failSkillUpdate) {
                    return M4CResult.Failure(si.goat.mobile.features.settings.M4CServiceError.ValidationFailed("denied"))
                }
                return basePreview.updateServerControls(environmentId, patch)
            }
        }
        val vm = SettingsSuiteViewModel(controlledService)
        val ctrl = vm.beta16
        ctrl.loadLiveVoiceByok("env-a")
        advanceUntilIdle()
        ctrl.beginEditingByokKey(LiveVoiceByokProvider.OPENAI)
        ctrl.updateByokDraftKey("sk-slow")
        ctrl.saveByokKey()
        runCurrent()
        assertTrue(ctrl.state.value.liveVoiceBusy)

        // Switch to env-b while env-a save is still in-flight -> MUST unlock liveVoiceBusy!
        ctrl.loadLiveVoiceByok("env-b")
        advanceUntilIdle()
        assertFalse("Switching env must reset liveVoiceBusy", ctrl.state.value.liveVoiceBusy)
        slowSaveGate.complete(Unit)
        advanceUntilIdle()
        assertEquals("env-b", ctrl.state.value.liveVoiceEnvironmentId)
        assertFalse(
            "Stale env-a save must not overwrite env-b config",
            ctrl.state.value.liveVoiceConfig?.providers?.firstOrNull { it.provider == LiveVoiceByokProvider.OPENAI }?.hasStoredKey == true,
        )

        // 2. toggleSkill preserves other disabled skills even when serverControls was initially null & rolls back on failure.
        ctrl.loadSkills("env-skills")
        advanceUntilIdle()
        ctrl.toggleSkill("goat-docs", isBuiltIn = true, enabled = false)
        advanceUntilIdle()
        assertTrue("goat-docs" in ctrl.state.value.serverControls!!.disabledBuiltInSkills)
        ctrl.toggleSkill("goat-discipline", isBuiltIn = true, enabled = false)
        advanceUntilIdle()
        assertEquals(
            listOf("goat-discipline", "goat-docs"),
            ctrl.state.value.serverControls!!.disabledBuiltInSkills.sorted(),
        )
        // Rollback on failure
        failSkillUpdate = true
        ctrl.toggleSkill("goat-docs", isBuiltIn = true, enabled = true)
        advanceUntilIdle()
        assertFalse("Failed toggleSkill must roll back enabled state", ctrl.state.value.allSkills.first { it.name == "goat-docs" }.enabled)
        assertFalse(ctrl.state.value.serverControlsSaving)
        assertNotNull(ctrl.state.value.skillsError)

        // 3. inboxHostIsOffline treats isOnline=false as offline even if fleetStatus=ONLINE.
        val inconsistentHost = HostConnectionSummary(
            id = "env-stale",
            name = "Stale",
            routeKind = ConnectionRouteKind.PEN_RELAY,
            endpointSummary = "relay",
            isActive = false,
            isOnline = false,
            fleetStatus = FleetStatus.ONLINE,
        )
        assertTrue(inboxHostIsOffline(inconsistentHost))

        // 4. HandoffExpiringClipboard preserves clipboard across ON_STOP (clearClipboard = false) until 60s TTL,
        //    and clears immediately on resolve/dispose (clearClipboard = true).
        val context = RuntimeEnvironment.getApplication()
        val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        var expiredCalled = false
        val expiring = HandoffExpiringClipboard(context, backgroundScope, ttlMs = 60_000L)
        val queueVm = InboxQueueViewModel(PreviewGoatCoreClient(), backgroundScope)
        queueVm.attachHandoffClipboardForTest(expiring)

        // Browser-switch (ON_STOP) must preserve copied code so user can paste, then expire at 60s.
        expiring.copySensitive("Verification code", "BROWSER-CODE") { expiredCalled = true }
        queueVm.clearOpenedHandoffs(clearClipboard = false)
        assertEquals(
            "ON_STOP (clearClipboard = false) must preserve code for browser paste",
            "BROWSER-CODE",
            clipboard.primaryClip?.getItemAt(0)?.text?.toString(),
        )
        advanceTimeBy(60_500L)
        advanceUntilIdle()
        assertTrue("onExpired callback must fire after 60s", expiredCalled)
        val afterTtl = clipboard.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.text?.toString().orEmpty()
        assertFalse("60s TTL must clear sensitive clipboard", afterTtl.contains("BROWSER-CODE"))

        // Explicit close/dispose/resolve (clearClipboard = true) clears immediately.
        expiring.copySensitive("Verification code", "CLEAR-ME")
        assertEquals("CLEAR-ME", clipboard.primaryClip?.getItemAt(0)?.text?.toString())
        queueVm.clearOpenedHandoffs()
        val afterClear = clipboard.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.text?.toString().orEmpty()
        assertFalse("clearOpenedHandoffs(clearClipboard = true) must immediately clear sensitive clipboard", afterClear.contains("CLEAR-ME"))
        queueVm.close()

        // 5. SERVER_CUA_STRICT_INPUT_GUARDS toggle via LiveSettingsSuiteService.apply is strictly desktop-only.
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { true to "{}" }
        val (liveClient, socketId) = attachLiveClient(bridge, dispatcher, envId = "env-strict-guard")
        val denied = liveClient.settingsSuite.apply(
            si.goat.mobile.features.settings.pages.SettingsMutation.Toggle(SettingsControlIds.SERVER_CUA_STRICT_INPUT_GUARDS, true),
        )
        assertTrue("SERVER_CUA_STRICT_INPUT_GUARDS toggle must fail closed desktop-only", denied is M4CResult.Failure)
        assertTrue("No update_settings may be sent for strict input guards", bridge.sentRpcs.none { it.method == "update_settings" })

        // 6. Signin handoff OPENED must NOT dispatch handoff_take_over.
        bridge.emitInboundFrame(
            "env-strict-guard",
            socketId,
            JSONObject()
                .put("type", "inbox")
                .put(
                    "items",
                    JSONArray().put(
                        JSONObject()
                            .put("id", "dec-signin-b16")
                            .put("kind", "signin")
                            .put("title", "Sign in")
                            .put("pending", JSONObject().put("threadId", "thr-s").put("requestId", "req-s")),
                    ),
                )
                .toString(),
        )
        runCurrent()
        val signinItem = (liveClient as InboxQueueClient).inboxQueue.value.items.first { it.id == "dec-signin-b16" }
        val signinVm = InboxQueueViewModel(liveClient, backgroundScope)
        signinVm.handoff(signinItem, InboxHandoffAction.OPENED)
        runCurrent()
        assertTrue("signin OPENED must never dispatch handoff_take_over", bridge.sentRpcs.none { it.method == "handoff_take_over" })
        signinVm.close()
    }

    // ---- S3-02: Offline / Connecting / Auth-Expired Host Exclusion in Inbox ----

    @Test
    fun s3_02_offlineConnectingAndAuthExpiredHostsExcludedFromInboxCountsAndCards() = runTest {
        val onlineHost = HostConnectionSummary(
            id = "env-online",
            name = "Mac Studio",
            routeKind = ConnectionRouteKind.DIRECT_LAN,
            endpointSummary = "10.0.0.2",
            isActive = true,
            isOnline = true,
            fleetStatus = FleetStatus.ONLINE,
        )
        val offlineHost = HostConnectionSummary(
            id = "env-offline",
            name = "MacBook Offline",
            routeKind = ConnectionRouteKind.OFFLINE,
            endpointSummary = "offline",
            isActive = false,
            isOnline = false,
            fleetStatus = FleetStatus.OFFLINE,
        )
        val connectingHost = HostConnectionSummary(
            id = "env-connecting",
            name = "Linux Connecting",
            routeKind = ConnectionRouteKind.PEN_RELAY,
            endpointSummary = "connecting",
            isActive = false,
            isOnline = true,
            fleetStatus = FleetStatus.CONNECTING,
        )
        val authExpiredHost = HostConnectionSummary(
            id = "env-expired",
            name = "Office Auth Expired",
            routeKind = ConnectionRouteKind.PEN_RELAY,
            endpointSummary = "expired",
            isActive = false,
            isOnline = true,
            authExpired = true,
            fleetStatus = FleetStatus.ONLINE,
        )
        val hosts = listOf(onlineHost, offlineHost, connectingHost, authExpiredHost)

        assertFalse(inboxHostIsOffline(onlineHost))
        assertTrue(inboxHostIsOffline(offlineHost))
        assertTrue(inboxHostIsOffline(connectingHost))
        assertTrue(inboxHostIsOffline(authExpiredHost))

        val queueItems = listOf(
            InboxQueueItem(id = "q-on", kind = InboxQueueKind.APPROVAL, machineId = "env-online", machineLabel = "Mac Studio", threadTitle = "T1", title = "Online approval", environmentId = "env-online", requestId = "r1", threadId = "t1"),
            InboxQueueItem(id = "q-off", kind = InboxQueueKind.APPROVAL, machineId = "env-offline", machineLabel = "MacBook Offline", threadTitle = "T2", title = "Offline approval", environmentId = "env-offline", requestId = "r2", threadId = "t2"),
            InboxQueueItem(id = "q-conn", kind = InboxQueueKind.QUESTION, machineId = "env-connecting", machineLabel = "Linux Connecting", threadTitle = "T3", title = "Connecting question", environmentId = "env-connecting", requestId = "r3", threadId = "t3"),
            InboxQueueItem(id = "q-exp", kind = InboxQueueKind.HANDOFF, machineId = "env-expired", machineLabel = "Office Auth Expired", threadTitle = "T4", title = "Expired handoff", environmentId = "env-expired", requestId = "r4", threadId = "t4"),
        )
        val liveQueue = inboxLiveQueueItems(queueItems, hosts)
        assertEquals(listOf("q-on"), liveQueue.map { it.id })
        assertEquals(1, inboxLiveActionableBadgeCount(InboxQueueSnapshot(items = queueItems), hosts))

        // Verify InboxViewModel excludes offline/connecting/auth-expired host items from counts and cards
        val fakeWorkspace = MutableStateFlow(
            WorkspaceSnapshot(
                connectionState = CoreConnectionState.Connected("env-online", "Mac Studio", "Direct LAN"),
                activeEnvironmentName = "Mac Studio",
                accountInitial = "J",
                needsYouCount = 4,
                bots = emptyList(),
                threads = emptyList(),
                librarySections = emptyList(),
                hosts = hosts,
                inboxItems = listOf(
                    InboxItem(id = "i-on", kind = InboxItemKind.APPROVAL, bucket = InboxBucket.NEEDS_YOU, threadId = "env-online::t1", environmentName = "Mac Studio", title = "Online item", summary = "ok", createdRelativeLabel = "now", requiresAction = true),
                    InboxItem(id = "i-off", kind = InboxItemKind.APPROVAL, bucket = InboxBucket.NEEDS_YOU, threadId = "env-offline::t2", environmentName = "MacBook Offline", title = "Offline item", summary = "stale", createdRelativeLabel = "now", requiresAction = true),
                    InboxItem(id = "i-conn", kind = InboxItemKind.QUESTION, bucket = InboxBucket.NEEDS_YOU, threadId = "env-connecting::t3", environmentName = "Linux Connecting", title = "Connecting item", summary = "stale", createdRelativeLabel = "now", requiresAction = true),
                    InboxItem(id = "i-exp", kind = InboxItemKind.DECISION, bucket = InboxBucket.NEEDS_YOU, threadId = "env-expired::t4", environmentName = "Office Auth Expired", title = "Expired item", summary = "stale", createdRelativeLabel = "now", requiresAction = true),
                ),
            ),
        )
        val baseClient = PreviewGoatCoreClient()
        val fakeClient = object : GoatCoreClient by baseClient {
            override val workspace: StateFlow<WorkspaceSnapshot> = fakeWorkspace
        }
        val inboxVm = InboxViewModel(
            coreClient = fakeClient,
            scope = backgroundScope,
            computeDispatcher = UnconfinedTestDispatcher(testScheduler),
        )
        val ui = inboxVm.uiState.value
        assertEquals(1, ui.needsYouCount)
        assertEquals(1, ui.approvalCount)
        assertEquals(0, ui.questionCount)
        assertEquals(0, ui.decisionCount)
        assertEquals(listOf("i-on"), ui.waitingItems.map { it.id })
        assertEquals(listOf("Mac Studio"), ui.machineGroups.map { it.environmentName })
    }

    // ---- Test helper matching LiveBlindSpotSettingsConnectorsTest ----

    private fun TestScope.attachLiveClient(
        bridge: FakeNativeClientBridge,
        dispatcher: kotlinx.coroutines.CoroutineDispatcher,
        envId: String,
        httpHandler: ((method: String, path: String, body: String?) -> Pair<Int, String>)? = null,
    ): Pair<LiveGoatCoreClient, String> {
        val appContext = RuntimeEnvironment.getApplication()
        val store = InMemorySecretStore()
        store.putString(
            LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
            JSONArray().put(
                JSONObject()
                    .put("environmentId", envId)
                    .put("label", "Mac Studio")
                    .put("nodeId", "pennode26charbase32abcdefg")
                    .put("remoteNoisePubB64", ApprovalCodec.encode(ByteArray(32) { 0x22 }))
                    .put("deviceId", "phone-dev-b16-1")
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
                .put("label", "Mac Studio")
                .put("phoneId", "phone-local-b16-01")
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
                        .put("settings:write"),
                )
                .toString(),
        )
        runCurrent()
        return client to socketId
    }
}
